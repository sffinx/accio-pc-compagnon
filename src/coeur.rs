//! Cœur du service : l'état publié sur le canal (`docs/canal.md`) et les demandes de
//! l'interface.
//!
//! L'état rassemble le moteur (lancé par le service), le pont réseau (accès partout), la session
//! en cours et ce que l'écran sait faire (écrits par `session-ecran` et `ecran-etat`, voir
//! `ecran_session`), les appareils appairés (interface du moteur), l'association en cours et les
//! réglages. Chaque changement part en événement `etat` vers les clients abonnés.
//!
//! Le lien de connexion, le compte et le nom du PC dans le réseau ne vont **qu'au canal** :
//! `Etat` n'a pas `Debug`, rien de lui n'est écrit dans un journal ; le journal du service ne
//! reçoit que `EtatReseau::resume`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use accio_pc_protocole::canal::{Commande as Demande, erreur as reponse_erreur, ok as reponse_ok};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::association::EnCours;
use crate::canal::{self, Gestionnaire, Sortie};
use crate::code_manuel::CodeManuel;
use crate::config_moteur::{self, Identifiants};
use crate::ecran_session::{self, Mode, Possibilite};
use crate::installation_windows::socle::actualisation::{self, Offre};
use crate::moteur::natif::Natif;
use crate::reseau::{Commande, EtatReseau, Pont};
use accio_pc_protocole::ecran::Image;

/// Réglages du cœur, donnés par le service
pub struct Config {
    /// Dossier du service : journal, réglages, rapports
    pub racine: PathBuf,
    pub journal: PathBuf,
    /// Dossier du moteur (son exécutable)
    pub moteur: PathBuf,
    pub moteur_natif: bool,
    pub identifiants: Option<Identifiants>,
    /// Port de base (`ports`) : moteur, pare-feu, QR code
    pub base: u16,
    /// Pont réseau configuré
    pub reseau: bool,
    /// Laboratoire : affiche les données temporaires nécessaires aux bancs explicites.
    pub essai: bool,
    pub autonome: bool,
}

/// Ce que le cœur demande au service
pub trait Service: Send + Sync + 'static {
    /// Relève ce que l'écran sait faire, dans la session de la console (`accio-pc ecran-etat`)
    fn relever_ecran(&self) -> Result<(), String>;
    /// Arrête le moteur pour qu'il soit relancé
    fn relancer_moteur(&self);
    fn journal(&self, ligne: &str);
}

// --- État publié ---

#[derive(Serialize, Clone, Default, PartialEq)]
struct Pc {
    nom: String,
}

#[derive(Serialize, Clone, PartialEq)]
struct EtatMoteur {
    etat: &'static str,
}

#[derive(Serialize, Clone, Default, PartialEq)]
struct EtatSession {
    active: bool,
    appareil: Option<String>,
    definition: Option<String>,
}

#[derive(Serialize, Clone, Default, PartialEq)]
struct Acces {
    etat: String,
    // Adresse de routage, transmise seulement au téléphone par TLS mutuel.
    #[serde(skip)]
    adresse: String,
    lien: Option<String>,
    compte: Option<String>,
    nom: Option<String>,
    expiration: i64,
    relais: bool,
    erreur: Option<String>,
    appareil_reste_liste: bool,
}

#[derive(Serialize, Clone, Default, PartialEq)]
struct Ecran {
    modes: BTreeMap<Mode, Possibilite>,
    definition_pc: Option<String>,
}

#[derive(Serialize, Clone, PartialEq)]
struct Appareil {
    id: String,
    nom: String,
    derniere_connexion: i64,
}

#[derive(Serialize, Clone, PartialEq)]
struct EtatAssociation {
    etat: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    appareil: Option<String>,
}

/// Réglages de l'utilisateur, gardés par le service. Leur effet appartient à l'interface (icône
/// à l'ouverture de session) et aux mises à jour.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Reglages {
    pub pause: bool,
    pub demarrage_avec_windows: bool,
    pub mises_a_jour_auto: bool,
    pub image: Image,
}

impl Default for Reglages {
    fn default() -> Self {
        Self {
            pause: false,
            demarrage_avec_windows: true,
            mises_a_jour_auto: true,
            image: Image::default(),
        }
    }
}

/// Ce que le service garde entre deux démarrages (`<racine>\compagnon.json`)
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Persistant {
    noms: Noms,
    reglages: Reglages,
    appareil_reste_liste: bool,
}

/// Les noms affichés ne changent ni l’identité du PC ni les clés d’écran du moteur.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Noms {
    pc: Option<String>,
    appareils: BTreeMap<String, String>,
}

fn nom_affiche(v: &Value) -> Result<String, String> {
    let nom = v.as_str().ok_or("Nom invalide.")?;
    if nom
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err("Nom invalide.".into());
    }
    let nom = nom.trim();
    if nom.is_empty() || nom.chars().count() > 64 {
        return Err("Choisissez un nom de 1 à 64 caractères.".into());
    }
    Ok(nom.to_owned())
}

fn lire_preferences(racine: &std::path::Path) -> Result<Persistant, String> {
    let chemin = racine.join("compagnon.json");
    if !chemin.try_exists().map_err(|e| e.to_string())? {
        return Ok(Persistant::default());
    }
    let octets = crate::mises_a_jour::lire_borne(&chemin, 65536)?;
    serde_json::from_slice(&octets).map_err(|e| format!("Réglages illisibles : {e}"))
}

pub(crate) fn mises_automatiques(racine: &std::path::Path) -> Result<bool, String> {
    Ok(lire_preferences(racine)?.reglages.mises_a_jour_auto)
}

type MesuresMobile = (i64, [Option<u32>; 12], Option<[u32; 2]>);

/// L'état complet. Pas de `Debug` : il contient le lien de connexion.
#[derive(Serialize, Clone, PartialEq)]
struct Etat {
    licence: crate::licence::Vue,
    mode: &'static str,
    pare_feu: &'static str,
    pc: Pc,
    #[serde(skip)]
    noms: Noms,
    moteur: EtatMoteur,
    session: EtatSession,
    acces: Acces,
    ecran: Ecran,
    appareils: Vec<Appareil>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mise_a_jour: Option<Offre>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mesures_mobile: Option<MesuresMobile>,
    #[serde(skip)]
    recherche_maj: bool,
    #[serde(skip)]
    activation_locale: bool,
    #[serde(skip)]
    progression_maj: Option<u8>,
    association: EtatAssociation,
    reglages: Reglages,
}

impl Etat {
    fn nom_appareil<'a>(&'a self, a: &'a Appareil) -> &'a str {
        self.noms.appareils.get(&a.id).unwrap_or(&a.nom)
    }

    fn nom_session(&self) -> Option<&str> {
        let nom = self.session.appareil.as_deref()?;
        Some(
            self.appareils
                .iter()
                .find(|a| a.nom == nom)
                .map(|a| self.nom_appareil(a))
                .unwrap_or(nom),
        )
    }

    fn noms_reserves(&self) -> Vec<String> {
        self.appareils
            .iter()
            .map(|a| a.nom.clone())
            .chain(self.noms.appareils.values().cloned())
            .collect()
    }
}

// --- Cœur ---

/// Le QR et le code manuel ont un seul cycle de vie, même pendant leur remplacement.
struct AssociationActive {
    preuve: Arc<EnCours>,
    code: Arc<CodeManuel>,
}

pub struct Coeur {
    activation: std::sync::OnceLock<std::sync::mpsc::SyncSender<String>>,
    moi: Weak<Coeur>,
    config: Config,
    service: Box<dyn Service>,
    etat: Mutex<Etat>,
    enregistrement: Mutex<()>,
    // Réserve les deux verrous natifs jusqu’à la fermeture des entrées réseau.
    suspension: Mutex<Option<crate::installation_windows::maintenance::Reservation>>,
    abonnes: Mutex<Vec<Arc<Sortie>>>,
    /// Pont réseau en marche (le fil du service l'y met et l'en retire)
    pub pont: Mutex<Option<Pont>>,
    moteur: Mutex<Option<ControleMoteur>>,
    generation_moteur: AtomicU64,
    association: Mutex<Option<AssociationActive>>,
    /// Clés de propriétaire connues de ce PC (`<racine>\proprietaires.json`)
    proprietaires: crate::proprietaires::Registre,
    releve_en_cours: AtomicBool,
}

/// Durée de validité d'une association (le moteur garde une demande 5 minutes)
const DUREE_ASSOCIATION: Duration = Duration::from_secs(5 * 60);
/// Preuves d'association fausses admises avant d'arrêter l'association, comme le code manuel
const PREUVES_FAUSSES_MAX: u32 = crate::code_manuel::ESSAIS_MAX;

/// Sélection explicite du service ; une erreur native ne relance jamais l'ancien moteur.
#[derive(Clone)]
enum ControleMoteur {
    Natif(Arc<Natif>),
}

impl ControleMoteur {
    fn appareils(&self) -> Result<Vec<crate::moteur::Appareil>, String> {
        match self {
            Self::Natif(m) => {
                let mut ids = std::collections::HashSet::new();
                m.appareils()?
                    .into_iter()
                    .map(|a| {
                        let id = a.fingerprint.to_ascii_lowercase();
                        if id.len() != 64
                            || !id.bytes().all(|c| c.is_ascii_hexdigit())
                            || !ids.insert(id.clone())
                        {
                            return Err("identifiant d’appareil natif invalide ou dupliqué".into());
                        }
                        Ok(crate::moteur::Appareil {
                            name: a.name,
                            uuid: id,
                        })
                    })
                    .collect()
            }
        }
    }

    fn retirer(&self, id: &str) -> Result<bool, String> {
        match self {
            Self::Natif(m) => m.retirer_identifiant(id).map(|()| true),
        }
    }
}

impl Coeur {
    pub fn nouveau(config: Config, service: Box<dyn Service>) -> Arc<Coeur> {
        let persistant = lire_preferences(&config.racine).unwrap_or_else(|_| {
            service.journal("Réglages illisibles. Les modifications restent bloquées tant que le fichier est invalide.");
            let mut defaut = Persistant::default();
            // Un fichier illisible ne doit pas rouvrir des connexions suspendues.
            defaut.reglages.pause = !config.autonome && config.moteur_natif;
            defaut
        });
        let etat = Etat {
            licence: crate::licence::initiale(),
            mode: if config.autonome {
                "autonome"
            } else {
                "service"
            },
            pare_feu: if config.autonome {
                "regle_non_geree"
            } else {
                "socle"
            },
            pc: Pc {
                nom: persistant
                    .noms
                    .pc
                    .clone()
                    .unwrap_or_else(|| std::env::var("COMPUTERNAME").unwrap_or_default()),
            },
            noms: persistant.noms,
            moteur: EtatMoteur {
                etat: if persistant.reglages.pause {
                    "pause"
                } else {
                    "demarrage"
                },
            },
            session: EtatSession::default(),
            acces: Acces {
                etat: if config.reseau {
                    "demarrage".into()
                } else {
                    "indisponible".into()
                },
                appareil_reste_liste: persistant.appareil_reste_liste,
                ..Default::default()
            },
            ecran: if config.autonome {
                Ecran {
                    modes: BTreeMap::from([(Mode::Telquel, Possibilite::Possible)]),
                    definition_pc: None,
                }
            } else {
                Ecran::default()
            },
            appareils: Vec::new(),
            mise_a_jour: None,
            mesures_mobile: None,
            recherche_maj: false,
            activation_locale: false,
            progression_maj: None,
            association: EtatAssociation {
                etat: "aucune",
                appareil: None,
            },
            reglages: persistant.reglages,
        };
        let (proprietaires, erreur_proprietaires) =
            crate::proprietaires::Registre::charger(config.racine.join("proprietaires.json"));
        let coeur = Arc::new_cyclic(|moi| Coeur {
            activation: std::sync::OnceLock::new(),
            moi: moi.clone(),
            config,
            service,
            etat: Mutex::new(etat),
            enregistrement: Mutex::new(()),
            suspension: Mutex::new(None),
            abonnes: Mutex::new(Vec::new()),
            pont: Mutex::new(None),
            moteur: Mutex::new(None),
            generation_moteur: AtomicU64::new(0),
            association: Mutex::new(None),
            proprietaires,
            releve_en_cours: AtomicBool::new(false),
        });
        if let Some(e) = erreur_proprietaires {
            coeur.journal(&format!(
                "Clés de propriétaire illisibles, aucune admission par elles : {e}"
            ));
        }
        if !coeur.licence_valide() {
            let (vue, canal) = crate::licence::lancer(Arc::downgrade(&coeur), &coeur.config.racine);
            if let Some(tx) = canal {
                let _ = coeur.activation.set(tx);
            } else {
                coeur.publier_licence(vue);
            }
        }
        coeur.lire_ecran();
        coeur.lire_session();
        coeur
    }

    pub(crate) fn licence_valide(&self) -> bool {
        self.etat.lock().is_ok_and(|e| e.licence.autorise)
    }

    pub(crate) fn publier_licence(&self, vue: crate::licence::Vue) {
        let mut bascule = false;
        let mut signal = None;
        self.modifier(|e| {
            bascule = e.licence.autorise != vue.autorise;
            if e.licence.code != vue.code {
                signal = vue.code;
            }
            e.licence = vue;
        });
        if let Some(code) = signal {
            self.journal(&format!("Contrôle de la licence PC ({code})."));
        }
        if bascule {
            self.service.relancer_moteur();
        }
    }

    fn activer_licence(&self, demande: &Value) -> Result<Value, String> {
        let code = demande["parametres"]["code"]
            .as_str()
            .filter(|s| s.len() <= 80)
            .ok_or("Code de licence incorrect.")?;
        if self.licence_valide() {
            return Err("Ce PC est déjà activé.".into());
        }
        self.activation
            .get()
            .ok_or("Activation indisponible.")?
            .try_send(code.to_owned())
            .map_err(|_| "Vérification en cours.")?;
        Ok(json!({}))
    }

    pub fn autonome(&self) -> bool {
        self.config.autonome
    }

    pub fn offre(&self) -> accio_pc_protocole::Offre {
        if self.autonome() {
            accio_pc_protocole::Offre::autonome()
        } else {
            accio_pc_protocole::Offre::socle()
        }
    }

    pub fn journal(&self, ligne: &str) {
        self.service.journal(ligne);
    }

    pub(crate) fn publier_mise_a_jour(&self, offre: Option<Offre>) {
        self.modifier(|e| {
            // Seul le service qui a lancé l’activation garde sa réservation.
            // Le service cible suit le reçu, y compris sa validation finale.
            if e.activation_locale {
                if let Some(mut actuelle) = offre {
                    actuelle.installation = true;
                    e.mise_a_jour = Some(actuelle);
                }
            } else {
                e.mise_a_jour = offre;
            }
        });
    }

    fn json_etat(etat: &Etat) -> Value {
        let mut vue = serde_json::to_value(etat).unwrap_or(Value::Null);
        if etat.recherche_maj && vue["mise_a_jour"].is_object() {
            let m = &mut vue["mise_a_jour"];
            m["preparation"] = json!(true);
            if let Some(p) = etat.progression_maj {
                m["pourcentage"] = json!(p);
            }
            m["erreur"] = json!(false);
            m["nouvelle"] = Value::Null;
        }
        if let Some(appareils) = vue["appareils"].as_array_mut() {
            for (p, a) in appareils.iter_mut().zip(&etat.appareils) {
                p["nom"] = json!(etat.nom_appareil(a));
                p["tablette"] = json!(a.nom.starts_with("iPad"));
            }
            vue["session"]["appareil"] = json!(etat.nom_session());
        }
        vue
    }

    /// Modifie l'état ; s'il a changé, l'envoie aux abonnés
    fn modifier(&self, f: impl FnOnce(&mut Etat)) {
        let message = {
            let Ok(mut etat) = self.etat.lock() else {
                return;
            };
            let avant = etat.clone();
            f(&mut etat);
            if *etat == avant {
                return;
            }
            let mut m = Self::json_etat(&etat);
            if let Value::Object(o) = &mut m {
                o.insert("evenement".into(), json!("etat"));
            }
            m
        };
        if let Ok(mut abonnes) = self.abonnes.lock() {
            abonnes.retain(|s| s.envoyer(&message));
        }
    }

    /// Sérialiser les écritures, jamais les événements de la session sur une écriture disque.
    /// Les abonnés et le téléphone ne voient que les réglages réellement enregistrés.
    fn enregistrer(
        &self,
        changer: impl FnOnce(&Etat, &mut Persistant) -> Result<(), String>,
    ) -> Result<(), String> {
        let _garde = self
            .enregistrement
            .lock()
            .map_err(|_| "Réglages indisponibles.")?;
        let mut p = lire_preferences(&self.config.racine).map_err(|_| "Réglages illisibles.")?;
        {
            let e = self.etat.lock().map_err(|_| "État indisponible.")?;
            changer(&e, &mut p)?;
        }
        if serde_json::to_vec_pretty(&p)
            .map_err(|_| "Réglages invalides.")?
            .len()
            > 65536
        {
            return Err("Trop de réglages pour ce profil.".into());
        }
        ecran_session::ecrire_json(&self.config.racine.join("compagnon.json"), &p)
            .map_err(|_| "Enregistrement des réglages impossible.")?;
        self.modifier(|e| {
            if p.reglages.pause != e.reglages.pause {
                e.moteur.etat = if p.reglages.pause {
                    "suspension"
                } else {
                    "demarrage"
                };
            }
            e.reglages = p.reglages;
            e.acces.appareil_reste_liste = p.appareil_reste_liste;
            if p.noms.pc != e.noms.pc {
                e.pc.nom = p
                    .noms
                    .pc
                    .clone()
                    .unwrap_or_else(|| std::env::var("COMPUTERNAME").unwrap_or_default());
            }
            e.noms = p.noms;
        });
        Ok(())
    }

    // --- Événements venus du service ---

    /// Même supervision que le moteur historique, avec identité native locale protégée.
    pub fn attendre_moteur_natif(&self, dossier: PathBuf, port: u16) {
        self.attendre_controle(move || {
            Natif::charger(&dossier, port).map(|m| ControleMoteur::Natif(Arc::new(m)))
        });
    }

    pub fn moteur_natif(&self) -> Option<Arc<Natif>> {
        match self.controle_moteur()? {
            ControleMoteur::Natif(m) => Some(m),
        }
    }

    fn attendre_controle(
        &self,
        construire: impl Fn() -> Result<ControleMoteur, String> + Send + 'static,
    ) {
        let generation = match self.debut_lancement() {
            Ok(g) => g,
            Err(e) => {
                self.journal(&e);
                return;
            }
        };
        let Some(moi) = self.moi.upgrade() else {
            return;
        };
        std::thread::spawn(move || {
            let fin = Instant::now() + Duration::from_secs(90);
            let mut derniere = String::new();
            while Instant::now() < fin {
                if moi.generation_moteur.load(Ordering::Acquire) != generation {
                    return;
                }
                let essai = construire().and_then(|m| m.appareils().map(|a| (m, a)));
                match essai {
                    Ok((m, appareils)) => {
                        let Ok(mut place) = moi.moteur.lock() else {
                            return;
                        };
                        if moi.generation_moteur.load(Ordering::Acquire) != generation {
                            return;
                        }
                        *place = Some(m);
                        moi.publier_appareils(appareils);
                        moi.modifier(|e| {
                            e.moteur.etat = if e.session.active {
                                "en_session"
                            } else {
                                "pret"
                            }
                        });
                        moi.journal("Moteur prêt (interface jointe, certificat épinglé)");
                        return;
                    }
                    Err(e) => derniere = e,
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            if let Ok(_place) = moi.moteur.lock()
                && moi.generation_moteur.load(Ordering::Acquire) == generation
            {
                moi.journal(&format!("Moteur injoignable après 90 s : {derniere}"));
                moi.modifier(|e| e.moteur.etat = "erreur");
            }
        });
    }

    fn debut_lancement(&self) -> Result<u64, String> {
        let mut place = self.moteur.lock().map_err(|_| "verrou du moteur")?;
        let generation = self.generation_moteur.fetch_add(1, Ordering::AcqRel) + 1;
        *place = None;
        self.modifier(|e| e.moteur.etat = "demarrage");
        Ok(generation)
    }

    /// Le superviseur fournit le contrôle natif déjà épinglé, après son démarrage.
    /// Même état et mêmes commandes d'appareils pour l'interface existante.
    pub fn moteur_natif_lance(&self, moteur: Arc<Natif>) -> Result<(), String> {
        let generation = self.debut_lancement()?;
        let controle = ControleMoteur::Natif(moteur);
        let reponse = controle.appareils();
        let mut place = self.moteur.lock().map_err(|_| "verrou du moteur")?;
        if self.generation_moteur.load(Ordering::Acquire) != generation {
            return Err("démarrage natif annulé par le superviseur".into());
        }
        let appareils = match reponse {
            Ok(a) => a,
            Err(e) => {
                self.modifier(|etat| etat.moteur.etat = "erreur");
                return Err(e);
            }
        };
        *place = Some(controle);
        self.publier_appareils(appareils);
        self.modifier(|e| {
            e.moteur.etat = if e.session.active {
                "en_session"
            } else {
                "pret"
            }
        });
        self.journal("Moteur prêt (interface jointe, certificat épinglé)");
        Ok(())
    }

    pub(crate) fn image(&self) -> Result<Image, &'static str> {
        self.etat
            .lock()
            .map(|e| e.reglages.image)
            .map_err(|_| "indisponible")
    }

    /// État de pause persistant, y compris au redémarrage du service.
    pub fn en_pause(&self) -> bool {
        self.etat.lock().map_or(true, |e| e.reglages.pause)
    }

    fn changer_pause(&self, pause: bool) -> Result<Value, String> {
        if self.autonome() || !self.config.moteur_natif {
            return Err("Le service natif est requis.".into());
        }
        let mut garde = self
            .suspension
            .lock()
            .map_err(|_| "État de pause inaccessible.")?;
        if garde.is_some() {
            return Err("Mise en pause en cours.".into());
        }
        let reservation = if pause {
            if !self.config.racine.join("Punktfunk").is_dir() {
                return Err("Profil natif indisponible.".into());
            }
            let verrou =
                crate::installation_windows::maintenance::reserver_natif(&self.config.racine)?;
            Some(verrou.ok_or("Une session ou une mise à jour est en cours.")?)
        } else {
            None
        };
        self.enregistrer(|e, p| {
            let attendu = if pause { "pret" } else { "pause" };
            if e.session.active
                || e.moteur.etat != attendu
                || e.reglages.pause == pause
                || e.mise_a_jour
                    .as_ref()
                    .is_some_and(|o| o.obligatoire || o.installation)
            {
                return Err("Changement de pause indisponible.".into());
            }
            p.reglages.pause = pause;
            Ok(())
        })?;
        *garde = reservation;
        drop(garde);
        if pause {
            self.annuler_association();
            self.modifier(|e| {
                e.association = EtatAssociation {
                    etat: "aucune",
                    appareil: None,
                }
            });
        }
        self.service.relancer_moteur();
        Ok(json!({}))
    }

    /// Moteur arrêté (il sera relancé), ou lancement impossible
    pub fn moteur_arrete(&self, erreur: bool) {
        let Ok(mut place) = self.moteur.lock() else {
            self.journal("Arrêt du moteur : verrou indisponible");
            return;
        };
        self.generation_moteur.fetch_add(1, Ordering::AcqRel);
        *place = None;
        if let Ok(mut garde) = self.suspension.lock() {
            *garde = None;
        }
        self.modifier(|e| {
            e.moteur.etat = if e.reglages.pause {
                "pause"
            } else if erreur {
                "erreur"
            } else {
                "arrete"
            }
        });
    }

    /// Nouvel état du pont réseau
    pub fn pont_etat(&self, r: &EtatReseau) {
        let texte = |t: &str| (!t.is_empty()).then(|| t.to_owned());
        self.modifier(|e| {
            e.acces = Acces {
                etat: if r.etat.is_empty() {
                    "demarrage".into()
                } else {
                    r.etat.clone()
                },
                lien: texte(&r.lien),
                adresse: r.adresse.clone(),
                compte: texte(&r.compte),
                nom: texte(&r.nom),
                expiration: r.expiration,
                relais: r.relais,
                erreur: texte(&r.erreur),
                appareil_reste_liste: e.acces.appareil_reste_liste,
            }
        });
    }

    /// Pont arrêté (il sera relancé)
    pub fn pont_arrete(&self) {
        self.modifier(|e| {
            e.acces.etat = "demarrage".into();
            e.acces.lien = None;
            e.acces.relais = false;
            e.acces.adresse.clear();
        });
    }

    /// Session signalée par `session-ecran` : état relu ; à la fin, l'écran est relevé
    pub fn lire_session(&self) {
        if self.autonome() {
            return;
        }
        let Ok(dossier) = ecran_session::dossier() else {
            return;
        };
        let s = ecran_session::lire_session(&dossier);
        let fin = !s.active;
        self.modifier(|e| {
            e.session = EtatSession {
                active: s.active,
                appareil: s.appareil.clone(),
                definition: s.definition.clone(),
            };
            if matches!(e.moteur.etat, "pret" | "en_session") {
                e.moteur.etat = if s.active { "en_session" } else { "pret" };
            }
            for a in &mut e.appareils {
                if let Some(&t) = s.connexions.get(&a.nom) {
                    a.derniere_connexion = t;
                }
            }
        });
        if fin {
            self.actualiser_ecran();
        }
    }

    /// Relit ce que l'écran sait faire (fichier écrit par `ecran-etat` ou `session-ecran`)
    pub fn lire_ecran(&self) {
        if self.autonome() {
            return;
        }
        let Ok(dossier) = ecran_session::dossier() else {
            return;
        };
        let r = ecran_session::lire_etat_ecran(&dossier);
        self.modifier(|e| {
            e.ecran = Ecran {
                modes: if r.releve > 0 {
                    r.modes()
                } else {
                    BTreeMap::new()
                },
                definition_pc: r.definition(),
            }
        });
    }

    /// Relève l'écran dans la session de la console, sur un fil (un seul relevé à la fois)
    pub fn actualiser_ecran(&self) {
        if self.autonome() {
            return;
        }
        if self.releve_en_cours.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(moi) = self.moi.upgrade() else {
            self.releve_en_cours.store(false, Ordering::Release);
            return;
        };
        std::thread::spawn(move || {
            if let Err(e) = moi.service.relever_ecran() {
                moi.journal(&format!("Relevé de l'écran impossible : {e}"));
            }
            moi.lire_ecran();
            moi.releve_en_cours.store(false, Ordering::Release);
        });
    }

    fn controle_moteur(&self) -> Option<ControleMoteur> {
        self.moteur.lock().ok().and_then(|m| m.clone())
    }

    fn publier_appareils(&self, liste: Vec<crate::moteur::Appareil>) {
        let connexions = if self.autonome() {
            Default::default()
        } else {
            ecran_session::dossier()
                .map(|d| ecran_session::lire_session(&d).connexions)
                .unwrap_or_default()
        };
        self.modifier(|e| {
            e.appareils = liste
                .into_iter()
                .map(|a| Appareil {
                    derniere_connexion: connexions.get(&a.name).copied().unwrap_or(0),
                    id: a.uuid,
                    nom: a.name,
                })
                .collect();
        });
    }

    fn rafraichir_appareils(&self) {
        if let Some(m) = self.controle_moteur() {
            match m.appareils() {
                Ok(a) => self.publier_appareils(a),
                Err(e) => self.journal(&format!("Liste des appareils illisible : {e}")),
            }
        }
    }

    // --- Demandes ---

    fn traiter_demande(self: &Arc<Self>, demande: &Value, client: &Arc<Sortie>) -> Value {
        let id = demande.get("id").cloned().unwrap_or(Value::Null);
        let Some(_) = demande.get("demande").and_then(Value::as_str) else {
            return reponse_erreur(&id, "Demande illisible.");
        };
        let Some(commande) = Demande::lire(demande) else {
            return reponse_erreur(&id, "Demande inconnue.");
        };
        if !matches!(
            commande,
            Demande::Etat
                | Demande::Abonner
                | Demande::Diagnostic
                | Demande::AnnulerAssociation
                | Demande::RechercherMaj
                | Demande::InstallerMaj
                | Demande::Terminer
        ) && self
            .etat
            .lock()
            .is_ok_and(|e| e.mise_a_jour.as_ref().is_some_and(|o| o.obligatoire))
        {
            return reponse_erreur(&id, "Mise à jour nécessaire.");
        }
        if !self.licence_valide()
            && !matches!(
                commande,
                Demande::Etat
                    | Demande::Abonner
                    | Demande::Diagnostic
                    | Demande::AnnulerAssociation
                    | Demande::RechercherMaj
                    | Demande::InstallerMaj
                    | Demande::Terminer
                    | Demande::ActiverLicence
                    | Demande::Reparer
            )
        {
            return reponse_erreur(&id, "Activez la licence sur ce PC.");
        }
        let resultat = match commande {
            Demande::ActiverLicence => self.activer_licence(demande),
            Demande::Etat => Ok(self
                .etat
                .lock()
                .map(|e| Self::json_etat(&e))
                .unwrap_or(Value::Null)),
            Demande::Abonner => {
                if let Ok(mut a) = self.abonnes.lock()
                    && !a.iter().any(|s| Arc::ptr_eq(s, client))
                {
                    a.push(Arc::clone(client));
                }
                self.actualiser_ecran();
                Ok(json!({}))
            }
            Demande::Connexion => self.acces(Commande::Connexion),
            Demande::Prolonger => self.acces(Commande::Prolonger),
            Demande::Pause => self.acces(Commande::Pause),
            Demande::Reprise => self.acces(Commande::Reprise),
            Demande::Deconnexion => self.acces(Commande::Deconnexion).inspect(|_| {
                if let Err(erreur) = self.enregistrer(|_, p| {
                    p.appareil_reste_liste = true;
                    Ok(())
                }) {
                    self.journal(&erreur);
                }
            }),
            Demande::RappelVu => self
                .enregistrer(|_, p| {
                    p.appareil_reste_liste = false;
                    Ok(())
                })
                .map(|()| json!({})),
            Demande::Associer => self.demarrer_association(),
            Demande::AnnulerAssociation => {
                self.annuler_association();
                self.modifier(|e| {
                    e.association = EtatAssociation {
                        etat: "aucune",
                        appareil: None,
                    }
                });
                Ok(json!({}))
            }
            Demande::RetirerAppareil => {
                self.retirer_appareil(demande.get("parametres").and_then(|p| p.get("id")))
            }
            Demande::Reglage => self.ecrire_reglage(demande),
            Demande::EtatPolitique if self.autonome() => Ok(Value::Null),
            Demande::EtatPolitique => {
                crate::installation_windows::politique::consulter().map(|etat| json!(etat))
            }
            Demande::Reinitialiser => self.reinitialiser(&demande["parametres"]),
            Demande::Diagnostic => self.creer_diagnostic(),
            Demande::Reparer => self.reparer(),
            Demande::Terminer => self.terminer_diffusion(),
            Demande::RechercherMaj | Demande::InstallerMaj => {
                self.actualiser_compagnon(commande == Demande::InstallerMaj)
            }
        };
        match resultat {
            Ok(donnees) => reponse_ok(&id, donnees),
            Err(e) => reponse_erreur(&id, &e),
        }
    }

    fn terminer_diffusion(&self) -> Result<Value, String> {
        if self.autonome() {
            return Err("Service requis.".into());
        }
        let moteur = self.moteur_natif().ok_or("Moteur indisponible.")?;
        let debut = Instant::now();
        moteur.fermer_bureau()?;
        let commande = debut.elapsed().as_millis();
        let resultat = crate::service::terminer_session_native();
        self.journal(&format!(
            "Fin depuis le compagnon : moteur {commande} ms, écran {} ms, restauration {}",
            debut.elapsed().as_millis().saturating_sub(commande),
            if resultat.is_ok() {
                "confirmée"
            } else {
                "incomplète"
            }
        ));
        resultat?;
        Ok(json!({}))
    }

    fn actualiser_compagnon(self: &Arc<Self>, installer: bool) -> Result<Value, String> {
        if self.autonome() {
            return Err("Installation du service requise.".into());
        }
        let offre = actualisation::offre_installee()?.ok_or("Installation du service requise.")?;
        if self
            .etat
            .lock()
            .map_err(|_| "État inconnu.")?
            .session
            .active
        {
            return Err("Attendez la fin de la session.".into());
        }
        if installer {
            self.reserver_activation()?;
            let mut enfant = actualisation::lancer_activation().inspect_err(|_| {
                self.fin_activation(true);
            })?;
            let coeur = Arc::downgrade(self);
            std::thread::spawn(move || {
                let resultat = enfant.wait();
                // Si le service a été remplacé, le nouveau processus annonce sa propre version.
                // Sinon signaler un refus ou un report sans laisser l’écran bloqué en progression.
                if let Some(coeur) = coeur.upgrade() {
                    let echec = !resultat.is_ok_and(|s| s.success());
                    if echec {
                        coeur.journal("La mise à jour n’a pas pu être activée.");
                    }
                    coeur.fin_activation(echec);
                }
            });
        } else {
            let service = Arc::downgrade(self);
            self.lancer_recherche(offre, move || {
                let echec = actualisation::rechercher(|pct| {
                    if let Some(coeur) = service.upgrade() {
                        coeur.modifier(|e| e.progression_maj = Some(pct));
                    }
                })
                .is_err();
                let mut resultat = actualisation::offre_installee()?.ok_or("Offre absente.")?;
                resultat.erreur |= echec;
                Ok(resultat)
            })?;
        }
        Ok(json!({}))
    }

    // Le téléchargement peut durer quinze minutes. Le canal doit rester disponible
    // pour les commandes et les changements du minimum signé pendant le transfert.
    fn lancer_recherche(
        self: &Arc<Self>,
        offre: Offre,
        chercher: impl FnOnce() -> Result<Offre, String> + Send + 'static,
    ) -> Result<std::thread::JoinHandle<()>, String> {
        let mut reserve = false;
        self.modifier(|e| {
            if e.recherche_maj
                || e.session.active
                || offre.preparation
                || e.mise_a_jour
                    .as_ref()
                    .is_some_and(|o| o.installation || o.preparation)
            {
                return;
            }
            e.recherche_maj = true;
            e.mise_a_jour.get_or_insert(offre);
            reserve = true;
        });
        if !reserve {
            return Err("Recherche indisponible.".into());
        }
        let coeur = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("recherche-maj".into())
            .spawn(move || {
                let resultat = chercher();
                if let Some(coeur) = coeur.upgrade() {
                    let offre = resultat.unwrap_or_else(|_| Offre::indisponible());
                    if offre.erreur {
                        coeur.journal("La recherche de mise à jour n’a pas abouti.");
                    }
                    coeur.modifier(|e| {
                        e.recherche_maj = false;
                        e.progression_maj = None;
                        e.mise_a_jour = Some(offre);
                    });
                }
            })
            .map_err(|e| {
                self.modifier(|etat| etat.recherche_maj = false);
                format!("Lancement de la recherche : {e}")
            })
    }

    fn reserver_activation(&self) -> Result<(), String> {
        let mut reserve = false;
        self.modifier(|e| {
            if let Some(o) = e.mise_a_jour.as_mut()
                && o.nouvelle.is_some()
                && !e.recherche_maj
                && !o.installation
                && !e.session.active
            {
                e.activation_locale = true;
                o.installation = true;
                o.erreur = false;
                reserve = true;
            }
        });
        if reserve {
            Ok(())
        } else {
            Err("Activation indisponible.".into())
        }
    }

    fn fin_activation(&self, echec: bool) {
        self.modifier(|e| {
            e.activation_locale = false;
            if let Some(o) = e.mise_a_jour.as_mut()
                && o.installation
            {
                o.installation = false;
                o.erreur = echec;
            }
        });
    }

    fn acces(&self, c: Commande) -> Result<Value, String> {
        let mut pont = self
            .pont
            .lock()
            .map_err(|_| "Accès partout indisponible pour le moment.")?;
        let indisponible = "Accès partout indisponible pour le moment.";
        let Some(p) = pont.as_mut() else {
            return Err(indisponible.into());
        };
        if !p.en_marche() {
            return Err(indisponible.into());
        }
        p.commande(c).map(|()| json!({})).map_err(|e| {
            self.journal(&format!("Commande au pont réseau impossible : {e}"));
            indisponible.to_owned()
        })
    }

    fn annuler_association(&self) {
        if let Ok(mut place) = self.association.lock()
            && let Some(active) = place.take()
        {
            active.preuve.annuler();
        }
    }

    pub fn code_manuel(&self) -> Option<Arc<CodeManuel>> {
        self.association
            .lock()
            .ok()?
            .as_ref()
            .map(|a| Arc::clone(&a.code))
    }

    pub fn code_annule(&self, code: &Arc<CodeManuel>) {
        self.bloquer_association(|a| Arc::ptr_eq(&a.code, code));
    }

    fn bloquer_association(&self, cible: impl FnOnce(&AssociationActive) -> bool) {
        let Ok(mut place) = self.association.lock() else {
            return;
        };
        if !place.as_ref().is_some_and(cible) {
            return;
        }
        if let Some(active) = place.take() {
            active.preuve.annuler();
            self.modifier(|e| {
                e.association = EtatAssociation {
                    etat: "bloquee",
                    appareil: None,
                };
            });
        }
    }

    /// État du PC pour l'appli Accio PC (`collage`, message `pc.etat`) : ni lien, ni compte, ni
    /// nom du PC dans le réseau
    pub fn vue_pc(&self) -> Value {
        let Ok(e) = self.etat.lock() else {
            return Value::Null;
        };
        json!({
            "nom": e.pc.nom,
            "moteur": e.moteur.etat,
            "mode": e.mode,
            "pare_feu": e.pare_feu,
            "session": {
                "active": e.session.active,
                "appareil": e.nom_session(),
                "definition": e.session.definition,
            },
            "acces": {"etat": e.acces.etat, "expiration": e.acces.expiration,
                "adresse": e.acces.adresse},
            "appareils": e.appareils.iter().map(|a| json!({
                "nom": e.nom_appareil(a),
                "derniere_connexion": a.derniere_connexion,
            })).collect::<Vec<_>>(),
        })
    }

    /// Rapport de diagnostic de l'appli (`collage`, `MBDIAG1`), complété par celui du PC
    pub fn rapport_appli(&self, appareil: &str, rapport: &[u8]) -> Result<(), String> {
        if self.autonome() {
            return Err("Rapport distant indisponible en mode autonome.".into());
        }
        let contenu = self.contenu_diagnostic();
        let lecteur = canal::sid_console();
        match crate::diagnostic::creer_appli(
            &self.config.racine.join("Diagnostics"),
            appareil,
            rapport,
            &contenu,
            lecteur.as_deref(),
        ) {
            Ok(r) => {
                self.journal_copie(&r);
                if let Some(mobile) = crate::diagnostic::mesures_mobile(rapport) {
                    let encodage = self.mesure_recente();
                    self.modifier(|e| {
                        e.mesures_mobile = Some((ecran_session::maintenant(), mobile, encodage))
                    });
                }
                Ok(())
            }
            Err(e) => {
                self.journal(&format!("Rapport de l’application non enregistré : {e}"));
                Err("Le PC n’a pas pu enregistrer le rapport.".into())
            }
        }
    }

    fn demarrer_association(&self) -> Result<Value, String> {
        if !self.licence_valide() || self.en_pause() {
            return Err("PC en pause.".into());
        }
        let (moteur, generation) = {
            let place = self.moteur.lock().map_err(|_| "verrou du moteur")?;
            (
                place
                    .clone()
                    .ok_or("Le PC se prépare. Réessayez dans un instant.")?,
                self.generation_moteur.load(Ordering::Acquire),
            )
        };
        let empreinte_pc = match &moteur {
            ControleMoteur::Natif(m) => *m.empreinte(),
        };
        let port = self.config.base;
        let adresse = match crate::association::adresse_locale() {
            Some(a) => a,
            None if self.config.essai => std::net::Ipv4Addr::LOCALHOST,
            None => return Err("Aucun réseau.".into()),
        };
        // Argon2id : une fraction de seconde, une fois par association
        let a = crate::association::Association::nouvelle(&empreinte_pc, adresse, port).map_err(
            |e| {
                self.journal(&format!("Association impossible : {e}"));
                "Association impossible pour le moment.".to_owned()
            },
        )?;
        let qr = a.qr_svg().map_err(|e| {
            self.journal(&format!("QR code impossible : {e}"));
            "Association impossible pour le moment.".to_owned()
        })?;
        // Code manuel : ce que porte le QR code, envoyé à l'appli qui prouve le code
        let empreinte: String = empreinte_pc.iter().map(|o| format!("{o:02x}")).collect();
        let nom = self
            .etat
            .lock()
            .map(|e| e.pc.nom.clone())
            .unwrap_or_default();
        let code = CodeManuel::nouveau(&json!({
            "secret": a.secret(),
            "empreinte": empreinte,
            "port": port,
            "nom": nom,
            "moteur": "natif",
        }))
        .map_err(|e| {
            self.journal(&format!("Code manuel impossible : {e}"));
            "Association impossible pour le moment.".to_owned()
        })?;
        let affichage = code.affichage();
        let en_cours = a.en_cours();
        let mut place = self
            .association
            .lock()
            .map_err(|_| "verrou de l'association")?;
        if !self.licence_valide()
            || self.en_pause()
            || self.generation_moteur.load(Ordering::Acquire) != generation
        {
            return Err("Le PC se prépare. Réessayez dans un instant.".into());
        }
        if let Some(ancienne) = place.replace(AssociationActive {
            preuve: Arc::clone(&en_cours),
            code: Arc::new(code),
        }) {
            ancienne.preuve.annuler();
        }
        let expire_a = ecran_session::maintenant() + DUREE_ASSOCIATION.as_secs() as i64;
        let donnees = json!({"qr_svg": qr, "code": affichage, "expire_a": expire_a});
        self.modifier(|e| {
            e.association = EtatAssociation {
                etat: "attente",
                appareil: None,
            }
        });
        drop(place);
        self.journal("Association : en attente de l'appareil");
        let moi = self.moi.upgrade().ok_or("service en cours d'arrêt")?;
        std::thread::spawn(move || moi.surveiller_association(&en_cours, generation));
        Ok(donnees)
    }

    /// Fin du délai ou moteur relancé : l'association expire. L'approbation vient du canal,
    /// après la preuve de l'appareil ([`Coeur::approuver_association`]).
    fn surveiller_association(&self, en_cours: &Arc<EnCours>, generation: u64) {
        let fin = Instant::now() + DUREE_ASSOCIATION;
        loop {
            {
                let Ok(mut place) = self.association.lock() else {
                    return;
                };
                if en_cours.annulee()
                    || !place
                        .as_ref()
                        .is_some_and(|x| Arc::ptr_eq(&x.preuve, en_cours))
                {
                    return;
                }
                if Instant::now() >= fin
                    || self.generation_moteur.load(Ordering::Acquire) != generation
                {
                    self.modifier(|e| {
                        e.association = EtatAssociation {
                            etat: "expiree",
                            appareil: None,
                        }
                    });
                    *place = None;
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Association v3 qu'attend l'interface, pour le canal
    pub fn association_en_cours(&self) -> Option<Arc<EnCours>> {
        self.association
            .lock()
            .ok()
            .and_then(|a| a.as_ref().map(|active| Arc::clone(&active.preuve)))
            .filter(|a| !a.annulee())
    }

    /// L'appareil de ce certificat (`empreinte`) vient de prouver l'association sur le canal :
    /// sa demande d'appairage est approuvée, avec tous les droits. `Ok(None)` : sa demande n'est
    /// pas encore arrivée au moteur. Sérialisé avec l'annulation : une association annulée ou
    /// remplacée n'approuve plus rien.
    pub fn approuver_association(
        &self,
        en_cours: &Arc<EnCours>,
        empreinte: &[u8; 32],
    ) -> Result<Option<String>, String> {
        let mut place = self
            .association
            .lock()
            .map_err(|_| "verrou de l'association")?;
        if en_cours.annulee()
            || !place
                .as_ref()
                .is_some_and(|x| Arc::ptr_eq(&x.preuve, en_cours))
        {
            return Err("association terminée".into());
        }
        let Some(ControleMoteur::Natif(moteur)) = self.controle_moteur() else {
            return Err("moteur arrêté".into());
        };
        let noms = self
            .etat
            .lock()
            .map_err(|_| "état du compagnon indisponible")?
            .noms_reserves();
        let nom = nom_unique(&noms);
        let issue = match moteur.approuver_demande(en_cours.nom_demande(), empreinte, &nom) {
            Ok(None) => return Ok(None),
            issue => issue,
        };
        let accepte = issue.is_ok();
        self.modifier(|e| {
            e.association = EtatAssociation {
                etat: if accepte { "appaire" } else { "refusee" },
                appareil: accepte.then(|| nom.clone()),
            }
        });
        match &issue {
            Ok(_) => self.journal("Association : appareil prouvé et appairé"),
            Err(erreur) => self.journal(&format!("Association refusée : {erreur}")),
        }
        *place = None;
        drop(place);
        if accepte {
            self.rafraichir_appareils();
        }
        issue.map(|_| Some(nom))
    }

    /// Appareil déjà appairé et pleinement autorisé qui a prouvé l'association (l'appli avait
    /// oublié ce PC) : le moteur accorde déjà sa demande, rien à approuver. L'association se
    /// termine sous son nom.
    pub fn reprendre_association(
        &self,
        en_cours: &Arc<EnCours>,
        appareil: &str,
    ) -> Result<(), String> {
        let mut place = self
            .association
            .lock()
            .map_err(|_| "verrou de l'association")?;
        if en_cours.annulee()
            || !place
                .as_ref()
                .is_some_and(|x| Arc::ptr_eq(&x.preuve, en_cours))
        {
            return Err("association terminée".into());
        }
        self.modifier(|e| {
            e.association = EtatAssociation {
                etat: "appaire",
                appareil: Some(appareil.to_owned()),
            }
        });
        self.journal("Association : appareil déjà appairé, prouvé de nouveau");
        *place = None;
        drop(place);
        Ok(())
    }

    /// Clés de propriétaire connues de ce PC
    pub fn proprietaires(&self) -> &crate::proprietaires::Registre {
        &self.proprietaires
    }

    /// Téléphone admis par une clé de propriétaire (signature vérifiée par le canal) : sa
    /// demande d'accès au moteur est approuvée sous un nom unique. `Ok(None)` : pas encore là.
    pub fn admettre_appareil(
        &self,
        nom_demande: &str,
        empreinte: &[u8; 32],
    ) -> Result<Option<String>, String> {
        let Some(ControleMoteur::Natif(moteur)) = self.controle_moteur() else {
            return Err("moteur arrêté".into());
        };
        let noms = self
            .etat
            .lock()
            .map_err(|_| "état du compagnon indisponible")?
            .noms_reserves();
        let nom = nom_unique(&noms);
        if moteur
            .approuver_demande(nom_demande, empreinte, &nom)?
            .is_none()
        {
            return Ok(None);
        }
        self.journal("Appareil admis par une clé de propriétaire");
        self.rafraichir_appareils();
        Ok(Some(nom))
    }

    /// Retrait demandé sur le canal avec la clé de propriétaire
    pub fn retirer_par_empreinte(&self, empreinte: &str) -> Result<(), String> {
        self.retirer_appareil(Some(&Value::String(empreinte.to_owned())))
            .map(|_| ())
    }

    /// Appareils connus : empreinte, nom, début de la dernière session
    pub fn liste_appareils(&self) -> Vec<(String, String, i64)> {
        self.etat
            .lock()
            .map(|e| {
                e.appareils
                    .iter()
                    .map(|a| {
                        (
                            a.id.clone(),
                            e.nom_appareil(a).to_owned(),
                            a.derniere_connexion,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Preuve d'association fausse sur le canal : après trop d'échecs, l'association s'arrête
    pub fn preuve_association_fausse(&self, en_cours: &Arc<EnCours>) {
        let echecs = en_cours.echec();
        if echecs < PREUVES_FAUSSES_MAX {
            self.journal(&format!(
                "Association : preuve fausse, {} essais restants",
                PREUVES_FAUSSES_MAX - echecs
            ));
            return;
        }
        self.bloquer_association(|a| Arc::ptr_eq(&a.preuve, en_cours));
    }
    fn retirer_appareil(&self, id: Option<&Value>) -> Result<Value, String> {
        let id = id.and_then(Value::as_str).ok_or("Appareil introuvable.")?;
        let moteur = self
            .controle_moteur()
            .ok_or("Le PC se prépare. Réessayez dans un instant.")?;
        let nom = self.etat.lock().ok().and_then(|e| {
            e.appareils
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.nom.clone())
        });
        let Some(nom) = nom else {
            return Err("Appareil introuvable.".into());
        };
        match moteur.retirer(id) {
            Ok(true) => {
                if !self.autonome()
                    && let Ok(d) = ecran_session::dossier()
                    && let Err(e) = ecran_session::oublier(&d, &nom)
                {
                    self.journal(&format!(
                        "Choix d'écran de l'appareil retiré non oublié : {e}"
                    ));
                }
                if let Err(e) = self.proprietaires.oublier_appareil(id) {
                    self.journal(&format!(
                        "Appareil retiré, clé de propriétaire non mise à jour : {e}"
                    ));
                }
                self.journal("Appareil retiré");
                self.rafraichir_appareils();
                if let Err(erreur) = self.enregistrer(|_, p| {
                    p.noms.appareils.remove(id);
                    Ok(())
                }) {
                    self.journal(&format!("Nom local non effacé. {erreur}"));
                }
                Ok(json!({}))
            }
            Ok(false) => Err("Retrait impossible. Réessayez.".into()),
            Err(e) => {
                self.journal(&format!("Retrait d'un appareil impossible : {e}"));
                Err("Retrait impossible. Réessayez.".into())
            }
        }
    }

    fn ecrire_reglage(&self, demande: &Value) -> Result<Value, String> {
        let p = demande.get("parametres").ok_or("Réglage inconnu.")?;
        let cle = p
            .get("cle")
            .and_then(Value::as_str)
            .ok_or("Réglage inconnu.")?;
        let valeur = &p["valeur"];
        if cle == "pause" {
            return self.changer_pause(valeur.as_bool().ok_or("Valeur invalide.")?);
        }
        self.enregistrer(|etat, sauvegarde| {
            match cle {
                "demarrage_avec_windows" => {
                    sauvegarde.reglages.demarrage_avec_windows =
                        valeur.as_bool().ok_or("Valeur invalide.")?
                }
                "mises_a_jour_auto" => {
                    sauvegarde.reglages.mises_a_jour_auto =
                        valeur.as_bool().ok_or("Valeur invalide.")?
                }
                "ecran_pc" => {
                    let actif = valeur.as_bool().ok_or("Valeur invalide.")?;
                    if actif && (self.autonome() || etat.ecran.definition_pc.is_none()) {
                        return Err("Aucun écran du PC disponible.".into());
                    }
                    sauvegarde.reglages.image.ecran_pc = actif;
                }
                "qualite" => {
                    sauvegarde.reglages.image.qualite =
                        serde_json::from_value(valeur.clone()).map_err(|_| "Qualité inconnue.")?;
                }
                "nom_pc" => sauvegarde.noms.pc = Some(nom_affiche(valeur)?),
                "nom_appareil" => {
                    let id = p["id"].as_str().ok_or("Appareil introuvable.")?;
                    let cible = etat
                        .appareils
                        .iter()
                        .find(|a| a.id == id)
                        .ok_or("Appareil introuvable.")?;
                    let nom = nom_affiche(valeur)?;
                    let minuscule = nom.to_lowercase();
                    if etat.appareils.iter().any(|a| {
                        a.id != id
                            && (a.nom.to_lowercase() == minuscule
                                || etat.nom_appareil(a).to_lowercase() == minuscule)
                    }) {
                        return Err("Ce nom est déjà utilisé.".into());
                    }
                    if nom == cible.nom {
                        sauvegarde.noms.appareils.remove(id);
                    } else {
                        sauvegarde.noms.appareils.insert(id.to_owned(), nom);
                    }
                }
                _ => return Err("Réglage inconnu.".into()),
            }
            Ok(())
        })?;
        Ok(json!({}))
    }

    fn programmes(&self) -> Result<crate::pare_feu::Programmes, String> {
        Ok(crate::pare_feu::Programmes {
            moteur: self.config.moteur.join(if self.config.moteur_natif {
                "punktfunk-host.exe"
            } else {
                config_moteur::EXECUTABLE
            }),
            compagnon: std::env::current_exe().map_err(|e| e.to_string())?,
            pont: crate::reseau::chemin_exe()?,
            base: self.config.base,
        })
    }

    fn reinitialiser(&self, parametres: &Value) -> Result<Value, String> {
        let garder = parametres["garder"].as_bool().ok_or("Choix manquant.")?;
        let mut attendus: Vec<String> = serde_json::from_value(parametres["appareils"].clone())
            .map_err(|_| "Liste des appareils absente.")?;
        if self.autonome()
            || !self.config.moteur_natif
            || !self.config.racine.join("Punktfunk").is_dir()
        {
            return Err("Profil natif indisponible.".into());
        }
        let _reservation =
            crate::installation_windows::maintenance::reserver_natif(&self.config.racine)?
                .ok_or("Une session ou une mise à jour est en cours.")?;
        // Garder les nouvelles preuves d’association en attente pendant la vérification
        // de la liste confirmée et l’éventuel retrait.
        let association = self
            .association
            .lock()
            .map_err(|_| "Association indisponible.")?;
        if association.is_some() {
            return Err("Association en cours.".into());
        }
        let deconnecter = {
            let e = self.etat.lock().map_err(|_| "État indisponible.")?;
            if e.session.active
                || e.moteur.etat != "pret"
                || e.reglages.pause
                || e.mise_a_jour
                    .as_ref()
                    .is_some_and(|m| m.installation || m.obligatoire)
            {
                return Err("Réinitialisation indisponible.".into());
            }
            e.acces.compte.is_some() || e.acces.lien.is_some() || e.acces.etat == "actif"
        };
        lire_preferences(&self.config.racine).map_err(|_| "Réglages illisibles.")?;
        if !garder {
            let moteur = self.controle_moteur().ok_or("Moteur indisponible.")?;
            let appareils = moteur.appareils()?;
            let mut ids: Vec<_> = appareils.iter().map(|a| a.uuid.clone()).collect();
            ids.sort_unstable();
            attendus.sort_unstable();
            if ids != attendus {
                self.publier_appareils(appareils);
                return Err("La liste des appareils a changé.".into());
            }
            self.publier_appareils(appareils);
            for id in ids {
                self.retirer_appareil(Some(&Value::String(id)))?;
            }
            if !moteur.appareils()?.is_empty() {
                return Err("Retrait des appareils incomplet.".into());
            }
        }
        if deconnecter {
            self.acces(Commande::Deconnexion)?;
        }
        self.enregistrer(|_, p| {
            *p = Persistant {
                appareil_reste_liste: deconnecter,
                ..Persistant::default()
            };
            Ok(())
        })?;
        Ok(json!({}))
    }

    fn reparer(&self) -> Result<Value, String> {
        if self.autonome() {
            return Err("Cette commande nécessite le service.".into());
        }
        let disponible = || -> Result<(bool, bool), String> {
            let e = self.etat.lock().map_err(|_| "État indisponible.")?;
            if e.session.active
                || e.reglages.pause
                || e.moteur.etat == "en_session"
                || e.mise_a_jour
                    .as_ref()
                    .is_some_and(|m| m.installation || m.obligatoire || m.preparation)
            {
                return Err(
                    "Réparation indisponible pendant une session, une pause ou une mise à jour."
                        .into(),
                );
            }
            Ok((
                e.moteur.etat == "pret",
                !self.config.reseau || e.acces.etat != "erreur",
            ))
        };
        disponible()?;
        // Même exclusion qu’une réinitialisation. Une association ou une session
        // peut avoir commencé entre le clic et la réception sur le canal.
        let _reservation = if self.config.moteur_natif {
            if !self.config.racine.join("Punktfunk").is_dir() {
                return Err("Profil du moteur indisponible.".into());
            }
            Some(
                crate::installation_windows::maintenance::reserver_natif(&self.config.racine)?
                    .ok_or("Une session ou une mise à jour est en cours.")?,
            )
        } else {
            None
        };
        let (moteur_pret, reseau_pret) = disponible()?;
        let p = self.programmes()?;
        if self.config.moteur_natif {
            let socle = actualisation::offre_installee()?.is_some();
            let regles = crate::pare_feu::regles_du_service(&p, socle)?;
            let reseau_pret = reseau_pret
                && (!self.config.reseau
                    || self
                        .pont
                        .lock()
                        .map_err(|_| "Pont réseau inaccessible.")?
                        .is_some());
            let mut modifie = false;
            for regle in &regles {
                let cible = std::slice::from_ref(regle);
                if !crate::pare_feu::presentes_precises(cible)? {
                    // Ajouter seulement une règle manquante. Refuser toute règle modifiée.
                    crate::pare_feu::installer_precises(cible)?;
                    modifie = true;
                }
            }
            if !crate::pare_feu::presentes_precises(&regles)? {
                return Err("Règles de connexion incomplètes.".into());
            }
            if moteur_pret && reseau_pret {
                self.journal(if modifie {
                    "Réparation : règles de connexion rétablies."
                } else {
                    "Vérification : service et règles de connexion opérationnels."
                });
                return Ok(json!({"modifie": modifie}));
            }
        } else {
            crate::pare_feu::installer(&p)?;
        }
        crate::dossiers::proteger(&self.config.racine, crate::dossiers::SYSTEME)?;
        self.service.relancer_moteur();
        if let Some(p) = self
            .pont
            .lock()
            .map_err(|_| "Pont réseau inaccessible.")?
            .as_mut()
        {
            p.arreter(Duration::from_secs(10))?;
        }
        self.journal("Réparation : redémarrage du moteur et du pont demandé.");
        Ok(json!({"modifie":true, "redemarrage":true}))
    }

    /// Échec de la copie d'un rapport pour l'utilisateur de la console (le rapport est gardé)
    fn journal_copie(&self, rapport: &crate::diagnostic::Rapport) {
        if let Err(e) = &rapport.copie {
            self.journal(&format!(
                "Copie du rapport pour l'utilisateur impossible : {e}"
            ));
        }
    }

    fn creer_diagnostic(&self) -> Result<Value, String> {
        if self.autonome() {
            return Err("Cette commande nécessite le service.".into());
        }
        let contenu = self.contenu_diagnostic();
        let lecteur = canal::sid_console();
        crate::diagnostic::creer(
            &self.config.racine.join("Diagnostics"),
            &contenu,
            lecteur.as_deref(),
        )
        .map(|r| {
            self.journal("Rapport de diagnostic créé");
            self.journal_copie(&r);
            json!({"chemin": r.chemin.to_string_lossy()})
        })
        .map_err(|e| {
            self.journal(&format!("Rapport de diagnostic impossible : {e}"));
            "Rapport impossible à créer.".to_owned()
        })
    }

    fn mesure_recente(&self) -> Option<[u32; 2]> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f =
            std::fs::File::open(self.config.journal.with_file_name("moteur-sortie.log")).ok()?;
        let longueur = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(longueur.saturating_sub(256 * 1024)))
            .ok()?;
        let mut fin = Vec::new();
        f.take(256 * 1024).read_to_end(&mut fin).ok()?;
        crate::diagnostic::mesure_encodage(&String::from_utf8_lossy(&fin))
    }

    fn contenu_diagnostic(&self) -> crate::diagnostic::Contenu {
        use crate::diagnostic::{Contenu, Journal, avertissements, toutes_les_lignes};
        let (etat, masques) = match self.etat.lock() {
            Ok(e) => (Some(e.clone()), {
                let mut m = vec![e.pc.nom.clone()];
                m.extend(std::env::var("COMPUTERNAME").ok());
                m.extend(e.noms.appareils.values().cloned());
                m.extend(e.acces.nom.clone());
                m.extend(e.acces.compte.clone());
                m.extend(
                    e.appareils
                        .iter()
                        .map(|a| a.nom.clone())
                        .filter(|n| !n.starts_with("iPhone")),
                );
                m
            }),
            Err(_) => (None, Vec::new()),
        };
        let mut masques = masques;
        masques.extend(canal::nom_console());
        let mut sections = Vec::new();
        // Relevé frais : celui d'avant la session ne montre pas la disposition qu'elle a
        // appliquée (même image en 60 Hz…)
        if !self.autonome() && !self.releve_en_cours.swap(true, Ordering::AcqRel) {
            if let Err(e) = self.service.relever_ecran() {
                self.journal(&format!("Relevé de l'écran impossible : {e}"));
            }
            self.releve_en_cours.store(false, Ordering::Release);
        }
        let ecran = ecran_session::dossier()
            .map(|d| ecran_session::lire_etat_ecran(&d))
            .unwrap_or_default();
        sections.push(("Matériel et écrans", ecran.materiel.clone()));
        let version = etat
            .as_ref()
            .and_then(|e| e.mise_a_jour.as_ref())
            .map(|m| m.version.clone());
        if let Some(e) = etat {
            let maintenant = ecran_session::maintenant();
            let mut l = vec![
                format!("Moteur : {}", e.moteur.etat),
                format!(
                    "Session : {}",
                    if e.session.active {
                        format!(
                            "en cours, écran demandé en {}",
                            e.session
                                .definition
                                .as_deref()
                                .unwrap_or("définition inconnue")
                        )
                    } else {
                        "aucune".into()
                    }
                ),
                format!(
                    "Accès partout : {}{}{}",
                    e.acces.etat,
                    if e.acces.relais { ", relais actif" } else { "" },
                    e.acces
                        .erreur
                        .as_deref()
                        .map(|x| format!(", erreur : {x}"))
                        .unwrap_or_default()
                ),
            ];
            if e.acces.expiration > 0 {
                l.push(format!(
                    "Fin de la connexion au compte dans {} jours",
                    (e.acces.expiration - maintenant) / 86_400
                ));
            }
            l.push(format!("Ports : base {}", self.config.base));
            l.push(format!("Appareils associés : {}", e.appareils.len()));
            l.push(format!("Association : {}", e.association.etat));
            l.push(format!(
                "Écran du PC : {} ; modes : {}",
                e.ecran
                    .definition_pc
                    .as_deref()
                    .unwrap_or("définition inconnue"),
                e.ecran
                    .modes
                    .iter()
                    .map(|(m, p)| format!(
                        "{} {}",
                        m.texte(),
                        serde_json::to_value(p)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default()
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            if let Some(err) = &ecran.erreur {
                l.push(format!("Relevé de l'écran incomplet : {err}"));
            }
            l.push(format!(
                "Réglages : démarrage avec Windows {}, mises à jour automatiques {}",
                e.reglages.demarrage_avec_windows, e.reglages.mises_a_jour_auto
            ));
            if let Some(r) = std::fs::read(self.config.journal.with_file_name("moteur-sortie.log"))
                .ok()
                .and_then(|o| {
                    // Fin du journal seulement : les relevés de la dernière session
                    let debut = o.len().saturating_sub(256 * 1024);
                    crate::diagnostic::resume_encodage(&String::from_utf8_lossy(&o[debut..]))
                })
            {
                l.push(r);
            }
            sections.push(("État", l));
        }
        let pare_feu = self
            .programmes()
            .and_then(|p| crate::pare_feu::decrire(&[&p.moteur, &p.compagnon, &p.pont]))
            .unwrap_or_else(|e| vec![format!("illisible : {e}")]);
        sections.push((
            "Pare-feu",
            if pare_feu.is_empty() {
                vec!["aucune règle d'Accio PC".into()]
            } else {
                pare_feu
            },
        ));
        let mut journaux = vec![Journal {
            titre: "Service",
            chemin: self.config.journal.clone(),
            lignes: 300,
            secondes: None,
            filtre: toutes_les_lignes,
        }];
        journaux.push(Journal {
            titre: "Moteur, sessions",
            chemin: self.config.journal.with_file_name("moteur-sortie.log"),
            lignes: 720,
            secondes: Some(6 * 60),
            filtre: crate::diagnostic::session_moteur,
        });
        if let Ok(d) = ecran_session::dossier() {
            journaux.push(Journal {
                titre: "Sessions",
                chemin: d.join("session.log"),
                lignes: 60,
                secondes: None,
                filtre: toutes_les_lignes,
            });
        }
        if let Some(i) = &self.config.identifiants {
            journaux.push(Journal {
                titre: "Moteur, avertissements et erreurs",
                chemin: i.config.join(config_moteur::JOURNAL),
                lignes: 100,
                secondes: None,
                filtre: avertissements,
            });
        }
        Contenu {
            version,
            sections,
            journaux,
            masques,
        }
    }
}

/// Nom de l'appareil dans le moteur, unique : « iPhone », « iPhone 2 »… Il sert aussi de clé au
/// choix de l'écran (`ACCIO_CLIENT_NAME` à chaque session).
fn nom_unique(existants: &[String]) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                "iPhone".to_owned()
            } else {
                format!("iPhone {n}")
            }
        })
        .find(|nom| !existants.contains(nom))
        .unwrap_or_else(|| "iPhone".into())
}

/// Le cœur vu du canal
pub struct Canal(pub Arc<Coeur>);

impl Gestionnaire for Canal {
    fn offre(&self) -> accio_pc_protocole::Offre {
        self.0.offre()
    }

    fn bonjour(&self) -> Value {
        self.0.actualiser_ecran();
        accio_pc_protocole::canal::bonjour(env!("CARGO_PKG_VERSION"), &self.offre())
    }

    fn traiter(&self, demande: &Value, client: &Arc<Sortie>) -> Value {
        self.0.traiter_demande(demande, client)
    }

    fn deconnecte(&self, client: &Arc<Sortie>) {
        if let Ok(mut a) = self.0.abonnes.lock() {
            a.retain(|s| !Arc::ptr_eq(s, client));
        }
    }

    fn journal(&self, ligne: &str) {
        self.0.journal(ligne);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    struct Faux;
    impl Service for Faux {
        fn relever_ecran(&self) -> Result<(), String> {
            Ok(())
        }
        fn relancer_moteur(&self) {}
        fn journal(&self, _: &str) {}
    }

    fn coeur(racine: &Path) -> Arc<Coeur> {
        coeur_mode(racine, false)
    }

    fn coeur_mode(racine: &Path, autonome: bool) -> Arc<Coeur> {
        coeur_configure(racine, autonome, false)
    }

    fn coeur_configure(racine: &Path, autonome: bool, moteur_natif: bool) -> Arc<Coeur> {
        Coeur::nouveau(
            Config {
                racine: racine.to_owned(),
                journal: racine.join("service.log"),
                moteur: racine.to_owned(),
                moteur_natif,
                identifiants: None,
                base: 48989,
                reseau: true,
                essai: false,
                autonome,
            },
            Box::new(Faux),
        )
    }

    fn sortie() -> Arc<Sortie> {
        crate::canal::tests_sortie()
    }

    #[test]
    fn la_licence_bloque_le_moteur_et_les_commandes_des_deux_modes() {
        use crate::licence::{Etat as Droit, Vue};
        for autonome in [true, false] {
            let c = coeur_mode(Path::new("."), autonome);
            let s = sortie();
            for etat in [
                Droit::Initiale,
                Droit::Expiree,
                Droit::Revoquee,
                Droit::Transferee,
                Droit::Signature,
            ] {
                c.publier_licence(Vue::de(etat));
                assert!(!c.licence_valide());
                for commande in [
                    "association.demarrer",
                    "acces.connexion",
                    "reglages.ecrire",
                    "appareils.retirer",
                ] {
                    let r = c.traiter_demande(&json!({"demande":commande}), &s);
                    assert_eq!(r["ok"], false);
                }
                let v = c.traiter_demande(&json!({"demande":"etat"}), &s);
                assert_eq!(v["donnees"]["licence"]["autorise"], false);
                assert!(v["donnees"]["licence"].get("secret").is_none());
            }
            c.publier_licence(Vue::de(Droit::Active));
            assert!(c.licence_valide());
            assert!(
                c.offre()
                    .negocier(&accio_pc_protocole::Offre::socle())
                    .expect("accord")
                    .capacites
                    .iter()
                    .any(|c| c == "licence")
            );
        }
    }

    #[test]
    fn autonome_refuse_les_commandes_machine_meme_sans_negociation() {
        let c = coeur_mode(Path::new("."), true);
        let s = sortie();
        let etat = c.traiter_demande(&json!({"demande": "etat"}), &s);
        assert_eq!(etat["donnees"]["mode"], "autonome");
        assert_eq!(etat["donnees"]["ecran"]["modes"]["telquel"], "possible");
        for commande in ["diagnostic.creer", "reparer"] {
            let r = c.traiter_demande(&json!({"demande": commande}), &s);
            assert_eq!(r["ok"], false, "{commande}");
        }
        let accord = c
            .offre()
            .negocier(&accio_pc_protocole::Offre::socle())
            .expect("accord");
        for capacite in [
            "ecran_virtuel",
            "ecran_verrouillage",
            "uac",
            "manettes",
            "diagnostic",
            "reparation",
        ] {
            assert!(!accord.permet(capacite));
        }
    }

    #[test]
    fn un_echec_perime_ne_bloque_pas_le_nouveau_code() {
        let c = coeur_mode(Path::new("."), true);
        let ancien = Arc::new(CodeManuel::nouveau(&json!({})).unwrap());
        let actif = Arc::new(CodeManuel::nouveau(&json!({})).unwrap());
        let preuve = Arc::new(EnCours::nouvelle("ABCDEFGHIJKLMNOP", &[7; 32]).unwrap());
        let autre = Arc::new(EnCours::nouvelle("ABCDEFGHIJKLMNOQ", &[7; 32]).unwrap());
        *c.association.lock().unwrap() = Some(AssociationActive {
            preuve: Arc::clone(&preuve),
            code: Arc::clone(&actif),
        });
        c.code_annule(&ancien);
        for _ in 0..PREUVES_FAUSSES_MAX {
            c.preuve_association_fausse(&autre);
        }
        assert!(Arc::ptr_eq(&actif, &c.code_manuel().unwrap()));
        assert!(!preuve.annulee());
        c.code_annule(&actif);
        assert!(preuve.annulee());
        assert!(c.code_manuel().is_none());
        assert!(c.association_en_cours().is_none());
        assert_eq!(c.etat.lock().unwrap().association.etat, "bloquee");
    }

    #[test]
    fn reinitialisation_exige_un_choix_et_refuse_une_session() -> Result<(), String> {
        let d = std::env::temp_dir().join(format!("accio-reset-{}", std::process::id()));
        std::fs::create_dir(&d).map_err(|e| e.to_string())?;
        std::fs::create_dir(d.join("Punktfunk")).map_err(|e| e.to_string())?;
        let c = coeur_configure(&d, false, true);
        let s = sortie();
        c.enregistrer(|_, p| {
            p.noms.pc = Some("Essai".to_string());
            p.reglages.mises_a_jour_auto = false;
            Ok(())
        })?;
        c.modifier(|e| {
            e.moteur.etat = "pret";
            e.session.active = true;
        });
        let demande =
            json!({"demande":"reglages.reinitialiser","parametres":{"garder":true,"appareils":[]}});
        assert_eq!(c.traiter_demande(&demande, &s)["ok"], false);
        c.modifier(|e| e.session.active = false);
        assert!(c.reinitialiser(&json!({"appareils":[]})).is_err());
        assert!(
            c.reinitialiser(&json!({"garder":false,"appareils":["absent"]}))
                .is_err()
        );
        assert!(!lire_preferences(&d)?.reglages.mises_a_jour_auto);
        assert_eq!(c.traiter_demande(&demande, &s)["ok"], true);
        assert!(lire_preferences(&d)? == Persistant::default());
        assert_ne!(c.vue_pc()["nom"], "Essai");
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
    }

    #[test]
    fn reparation_refusee_avant_toute_action_sur_une_session_ou_son_verrou() -> Result<(), String> {
        let d = std::env::temp_dir().join(format!("accio-verif-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Punktfunk")).map_err(|e| e.to_string())?;
        let c = coeur_configure(&d, false, true);
        c.modifier(|e| e.session.active = true);
        assert!(c.reparer().is_err());
        c.modifier(|e| e.session.active = false);
        let verrou = crate::installation_windows::maintenance::reserver_natif(&d)?
            .ok_or("Verrou absent.")?;
        assert!(c.reparer().is_err());
        drop(verrou);
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
    }

    #[test]
    fn pause_native_attend_la_fin_des_acces_et_resiste_a_la_relance() -> Result<(), String> {
        use crate::installation_windows::maintenance::reserver_natif;
        let d = std::env::temp_dir().join(format!("accio-pause-{}", std::process::id()));
        std::fs::create_dir(&d).map_err(|e| e.to_string())?;
        std::fs::create_dir(d.join("Punktfunk")).map_err(|e| e.to_string())?;
        let c = coeur_configure(&d, false, true);
        let s = sortie();
        let demande = |pause| json!({"demande":"reglages.ecrire","parametres":{"cle":"pause","valeur":pause}});
        assert!(!c.en_pause());
        assert_eq!(c.traiter_demande(&demande(true), &s)["ok"], false);
        c.modifier(|e| e.moteur.etat = "pret");
        let concurrent = reserver_natif(&d)?.ok_or("Verrou absent.")?;
        assert_eq!(c.traiter_demande(&demande(true), &s)["ok"], false);
        assert!(!c.en_pause());
        drop(concurrent);
        c.modifier(|e| e.session.active = true);
        assert_eq!(c.traiter_demande(&demande(true), &s)["ok"], false);
        c.modifier(|e| e.session.active = false);
        assert_eq!(c.traiter_demande(&demande(true), &s)["ok"], true);
        assert!(c.en_pause());
        assert_eq!(c.vue_pc()["moteur"], "suspension");
        assert!(reserver_natif(&d)?.is_none());
        assert_eq!(c.traiter_demande(&demande(false), &s)["ok"], false);
        c.moteur_arrete(false);
        assert!(reserver_natif(&d)?.is_some());
        assert_eq!(c.vue_pc()["moteur"], "pause");
        assert_eq!(c.demarrer_association(), Err("PC en pause.".into()));
        let relu = coeur_configure(&d, false, true);
        assert!(relu.en_pause());
        assert_eq!(relu.traiter_demande(&demande(false), &s)["ok"], true);
        assert!(!relu.en_pause());
        assert_eq!(relu.vue_pc()["moteur"], "demarrage");
        assert!(!coeur_configure(&d, false, true).en_pause());
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
    }

    #[test]
    fn noms_uniques() {
        assert_eq!(nom_unique(&[]), "iPhone");
        assert_eq!(nom_unique(&["iPhone".into()]), "iPhone 2");
        assert_eq!(
            nom_unique(&["iPhone".into(), "iPhone 2".into()]),
            "iPhone 3"
        );
        assert_eq!(nom_unique(&["iPhone 2".into()]), "iPhone");
    }

    #[test]
    fn renommer_preserve_les_identites_et_les_choix_ecran() -> Result<(), String> {
        let d = std::env::temp_dir().join(format!("accio-alias-{}", std::process::id()));
        std::fs::create_dir(&d).map_err(|e| e.to_string())?;
        let meme_liste = || {
            [("a", "iPhone"), ("b", "iPhone 2")]
                .into_iter()
                .map(|(id, nom)| crate::moteur::Appareil {
                    uuid: id.into(),
                    name: nom.into(),
                })
                .collect::<Vec<_>>()
        };
        let c = coeur_mode(&d, true);
        let s = sortie();
        c.publier_appareils(meme_liste());
        c.modifier(|e| {
            e.session.active = true;
            e.session.appareil = Some("iPhone".into());
            e.appareils[0].derniere_connexion = 15;
        });
        let changer = |cle: &str, id: &str, valeur: &str| {
            c.traiter_demande(
            &json!({"demande":"reglages.ecrire", "parametres":{"cle":cle,"id":id,"valeur":valeur}}), &s)
        };
        assert_eq!(changer("nom_pc", "", "  Bureau d’été  ")["ok"], true);
        for nom in ["", "  ", "avec\nretour", "test\u{202e}", &"a".repeat(65)] {
            assert_eq!(changer("nom_pc", "", nom)["ok"], false);
        }
        assert_eq!(changer("nom_appareil", "inconnu", "Test")["ok"], false);
        assert_eq!(changer("nom_appareil", "a", "iphone 2")["ok"], false);
        assert_eq!(changer("nom_appareil", "a", "Téléphone")["ok"], true);
        assert_eq!(changer("nom_appareil", "b", "TÉLÉPHONE")["ok"], false);
        assert_eq!(changer("nom_appareil", "b", "iPhone 3")["ok"], true);
        let v = c.vue_pc();
        assert_eq!(v["nom"], "Bureau d’été");
        assert_eq!(v["session"]["appareil"], "Téléphone");
        assert_eq!(v["appareils"][0]["nom"], "Téléphone");
        assert_eq!(v["appareils"][0]["derniere_connexion"], 15);
        assert!(v["appareils"][0].get("id").is_none());
        let local = c.traiter_demande(&json!({"demande":"etat"}), &s);
        assert_eq!(local["donnees"]["session"]["appareil"], "Téléphone");
        assert_eq!(local["donnees"]["appareils"][0]["id"], "a");
        assert!(local["donnees"].get("noms").is_none());
        {
            let e = c.etat.lock().map_err(|_| "État")?;
            assert_eq!(e.appareils[0].nom, "iPhone");
            assert_eq!(e.session.appareil.as_deref(), Some("iPhone"));
            assert_eq!(nom_unique(&e.noms_reserves()), "iPhone 4");
        }
        let relu = coeur_mode(&d, true);
        let mut liste = meme_liste();
        liste.reverse();
        relu.publier_appareils(liste);
        assert_eq!(relu.vue_pc()["nom"], "Bureau d’été");
        assert_eq!(
            relu.liste_appareils()[1],
            ("a".into(), "Téléphone".into(), 0)
        );
        assert_eq!(changer("nom_appareil", "a", "iPhone")["ok"], true);
        assert!(!lire_preferences(&d)?.noms.appareils.contains_key("a"));
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
    }

    #[test]
    fn echec_ecriture_ne_publie_pas_le_reglage_et_conserve_le_profil() -> Result<(), String> {
        let d = std::env::temp_dir().join(format!("accio-ecriture-{}", std::process::id()));
        std::fs::create_dir(&d).map_err(|e| e.to_string())?;
        let fichier = d.join("compagnon.json");
        let bloque = fichier.with_extension("json.tmp");
        let initial = br#"{"reglages":{"mises_a_jour_auto":false}}"#;
        std::fs::write(&fichier, initial).map_err(|e| e.to_string())?;
        let c = coeur_mode(&d, true);
        let s = sortie();
        let avant = c.vue_pc();
        c.traiter_demande(&json!({"demande":"abonner"}), &s);
        let renommer = || {
            c.traiter_demande(
            &json!({"demande":"reglages.ecrire","parametres":{"cle":"nom_pc","valeur":"Bureau test"}}), &s)
        };
        std::fs::create_dir(&bloque).map_err(|e| e.to_string())?;
        assert_eq!(renommer()["ok"], false);
        assert_eq!(c.vue_pc(), avant);
        assert!(crate::canal::tests_messages(&s).is_empty());
        assert_eq!(std::fs::read(&fichier).map_err(|e| e.to_string())?, initial);
        std::fs::remove_dir(&bloque).map_err(|e| e.to_string())?;
        assert_eq!(renommer()["ok"], true);
        assert!(!mises_automatiques(&d)?);
        std::fs::write(&fichier, "{").map_err(|e| e.to_string())?;
        assert_eq!(renommer()["ok"], false);
        assert_eq!(std::fs::read(&fichier).map_err(|e| e.to_string())?, b"{");
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
    }

    #[test]
    fn recherche_lente_garde_le_canal_et_le_minimum_disponibles() -> Result<(), String> {
        let c = coeur(Path::new("."));
        let s = sortie();
        let consulter =
            || c.traiter_demande(&json!({"demande":"etat"}), &s)["donnees"]["mise_a_jour"].clone();
        let mut offre = Offre {
            version: "0.2.0".into(),
            obligatoire: false,
            erreur: false,
            ..Offre::indisponible()
        };
        let (fin, attente) = std::sync::mpsc::channel();
        let fil = c.lancer_recherche(offre.clone(), move || {
            attente
                .recv_timeout(Duration::from_secs(10))
                .map_err(|e| e.to_string())
        })?;
        assert_eq!(consulter()["preparation"], true);
        assert!(
            c.lancer_recherche(offre.clone(), || unreachable!())
                .is_err()
        );
        offre.obligatoire = true;
        c.publier_mise_a_jour(Some(offre.clone()));
        assert_eq!(consulter()["obligatoire"], true);
        assert_eq!(consulter()["preparation"], true);
        assert_eq!(
            c.traiter_demande(&json!({"demande":"reparer"}), &s)["ok"],
            false
        );
        offre.nouvelle = Some("0.3.0".into());
        fin.send(offre.clone())
            .map_err(|_| "Recherche interrompue.")?;
        fil.join().map_err(|_| "Fil de recherche interrompu.")?;
        assert_eq!(consulter()["nouvelle"], "0.3.0");
        assert_eq!(consulter()["preparation"], false);
        c.lancer_recherche(offre, || Err("Reçu illisible.".into()))?
            .join()
            .map_err(|_| "Fil de recherche interrompu.")?;
        let erreur = consulter();
        assert_eq!(erreur["obligatoire"], true);
        assert_eq!(erreur["erreur"], true);
        assert_eq!(erreur["preparation"], false);
        Ok(())
    }

    #[test]
    fn relecture_du_recu_ne_termine_pas_une_activation_en_cours() {
        let c = coeur(Path::new("."));
        let s = sortie();
        let offre = Offre {
            version: "1.0.0".into(),
            nouvelle: Some("1.0.1".into()),
            obligatoire: false,
            erreur: false,
            ..Offre::indisponible()
        };
        let lire =
            || c.traiter_demande(&json!({"demande":"etat"}), &s)["donnees"]["mise_a_jour"].clone();
        c.publier_mise_a_jour(Some(offre.clone()));
        assert!(c.reserver_activation().is_ok());
        assert!(c.reserver_activation().is_err());
        c.publier_mise_a_jour(Some(offre));
        assert_eq!(lire()["installation"], true);
        c.publier_mise_a_jour(None);
        assert_eq!(lire()["installation"], true);
        c.fin_activation(true);
        assert_eq!(lire()["installation"], false);
        assert_eq!(lire()["erreur"], true);
    }

    #[test]
    fn le_service_redemarre_libere_le_bureau_uniquement_apres_confirmation() {
        let c = coeur(Path::new("."));
        let s = sortie();
        let lire = || c.traiter_demande(&json!({"demande":"etat"}), &s)["donnees"].clone();
        let mut offre = Offre {
            version: "1.1.0".into(),
            obligatoire: false,
            installation: true,
            erreur: false,
            ..Offre::indisponible()
        };
        c.publier_mise_a_jour(Some(offre.clone()));
        c.modifier(|e| e.moteur.etat = "pret");
        let avant = lire();
        assert_eq!(avant["acces"]["etat"], "demarrage");
        assert_eq!(avant["mise_a_jour"]["installation"], true);
        assert!(avant["mise_a_jour"]["sequence_compte"].is_null());
        offre.installation = false;
        offre.sequence_compte = Some(2);
        c.publier_mise_a_jour(Some(offre));
        let apres = lire();
        assert_eq!(apres["mise_a_jour"]["installation"], false);
        assert_eq!(apres["mise_a_jour"]["sequence_compte"], 2);
    }

    #[test]
    fn mise_obligatoire_verrouille_les_mutations_du_service() {
        let c = coeur_mode(Path::new("."), true);
        let s = sortie();
        c.publier_mise_a_jour(Some(
            crate::installation_windows::socle::actualisation::Offre {
                version: "0.2.0".into(),
                nouvelle: Some("0.3.0".into()),
                obligatoire: true,
                preparation: false,
                sequence_compte: Some(2),
                erreur: false,
                installation: false,
            },
        ));
        for op in [
            "association.demarrer",
            "appareils.retirer",
            "acces.connexion",
            "reglages.ecrire",
            "reparer",
        ] {
            let r = c.traiter_demande(&json!({"demande":op}), &s);
            assert_eq!(r["erreur"], "Mise à jour nécessaire.", "{op}");
        }
        let etat = c.traiter_demande(&json!({"demande":"etat"}), &s);
        assert_eq!(etat["donnees"]["mise_a_jour"]["obligatoire"], true);
        c.publier_mise_a_jour(None);
        let r = c.traiter_demande(&json!({"demande":"reglages.ecrire"}), &s);
        assert_eq!(r["erreur"], "Réglage inconnu.");
    }

    #[test]
    fn demandes_et_reglages() {
        let d = std::env::temp_dir().join(format!("accio-coeur-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        let c = coeur(&d);
        let s = sortie();
        let r = c.traiter_demande(&json!({"id": 1, "demande": "etat"}), &s);
        assert_eq!(r["ok"], json!(true));
        let e = &r["donnees"];
        assert_eq!(e["moteur"]["etat"], json!("demarrage"));
        assert_eq!(e["acces"]["etat"], json!("demarrage"));
        assert_eq!(e["association"], json!({"etat": "aucune"}));
        assert_eq!(e["reglages"]["demarrage_avec_windows"], json!(true));
        assert!(e.get("evenement").is_none());

        // Abonnement : chaque changement arrive en événement
        let r = c.traiter_demande(&json!({"id": 2, "demande": "abonner"}), &s);
        assert_eq!(r["ok"], json!(true));
        let r = c.traiter_demande(
            &json!({"id": 3, "demande": "reglages.ecrire", "parametres": {"cle": "mises_a_jour_auto", "valeur": false}}),
            &s,
        );
        assert_eq!(r["ok"], json!(true), "{r}");
        let evenement = crate::canal::tests_messages(&s)
            .into_iter()
            .find(|m| m["evenement"] == json!("etat"))
            .expect("événement etat");
        assert_eq!(evenement["reglages"]["mises_a_jour_auto"], json!(false));
        let regler = |cle: &str, valeur: Value| {
            c.traiter_demande(
                &json!({"demande":"reglages.ecrire","parametres":{"cle":cle,"valeur":valeur}}),
                &s,
            )
        };
        assert_eq!(
            e["reglages"]["image"],
            json!({"ecran_pc":false,"qualite":"auto"})
        );
        assert_eq!(regler("qualite", json!("1440p"))["ok"], true);
        assert_eq!(regler("qualite", json!(1440))["ok"], false);
        assert_eq!(regler("qualite", json!("inconnue"))["ok"], false);
        assert_eq!(regler("ecran_pc", json!(1))["ok"], false);
        c.modifier(|e| e.ecran.definition_pc = None);
        assert_eq!(regler("ecran_pc", json!(true))["ok"], false);
        c.modifier(|e| e.ecran.definition_pc = Some("1920 × 1080".into()));
        assert_eq!(regler("ecran_pc", json!(true))["ok"], true);
        // Gardé entre deux démarrages
        let relu = coeur(&d);
        assert_eq!(
            serde_json::to_value(relu.image().unwrap()).unwrap(),
            json!({"ecran_pc":true,"qualite":"1440p"})
        );
        let r = relu.traiter_demande(&json!({"id": 4, "demande": "etat"}), &s);
        assert_eq!(r["donnees"]["reglages"]["mises_a_jour_auto"], json!(false));

        let erreur = |demande: Value| c.traiter_demande(&demande, &s)["erreur"].clone();
        assert_eq!(
            erreur(
                json!({"id": 5, "demande": "reglages.ecrire", "parametres": {"cle": "autre", "valeur": true}})
            ),
            json!("Réglage inconnu.")
        );
        assert_eq!(
            erreur(
                json!({"id": 6, "demande": "reglages.ecrire", "parametres": {"cle": "mises_a_jour_auto", "valeur": "oui"}})
            ),
            json!("Valeur invalide.")
        );
        assert_eq!(
            erreur(json!({"id": 7, "demande": "inconnue"})),
            json!("Demande inconnue.")
        );
        assert_eq!(
            erreur(json!({"id": 8, "demande": "acces.connexion"})),
            json!("Accès partout indisponible pour le moment.")
        );
        assert_eq!(
            erreur(json!({"id": 9, "demande": "association.demarrer"})),
            json!("Le PC se prépare. Réessayez dans un instant.")
        );
        assert_eq!(
            erreur(json!({"id": 10, "demande": "appareils.retirer", "parametres": {"id": "x"}})),
            json!("Le PC se prépare. Réessayez dans un instant.")
        );

        // Rappel de l'appareil resté dans la liste du compte
        c.modifier(|e| e.acces.appareil_reste_liste = true);
        let r = c.traiter_demande(&json!({"id": 11, "demande": "acces.rappel_vu"}), &s);
        assert_eq!(r["ok"], json!(true));
        let r = c.traiter_demande(&json!({"id": 12, "demande": "etat"}), &s);
        assert_eq!(r["donnees"]["acces"]["appareil_reste_liste"], json!(false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn etat_du_pont_sans_lien_dans_le_resume() {
        let d = std::env::temp_dir().join(format!("accio-coeur-pont-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        let c = coeur(&d);
        c.pont_etat(&EtatReseau {
            etat: "connexion-requise".into(),
            lien: "https://exemple.invalid/a/cle".into(),
            adresse: "100.64.0.10".into(),
            ..Default::default()
        });
        let s = sortie();
        let r = c.traiter_demande(&json!({"id": 1, "demande": "etat"}), &s);
        // Le lien va au canal…
        assert_eq!(
            r["donnees"]["acces"]["lien"],
            json!("https://exemple.invalid/a/cle")
        );
        // … jamais au rapport
        let texte = crate::diagnostic::rediger(&c.contenu_diagnostic());
        assert!(!texte.contains("exemple.invalid"), "{texte}");
        assert!(texte.contains("Accès partout : connexion-requise"));
        assert!(!texte.contains("100.64.0.10"));
        assert!(r["donnees"]["acces"]["adresse"].is_null());
        assert_eq!(c.vue_pc()["acces"]["adresse"], "100.64.0.10");
        assert!(c.vue_pc()["acces"]["lien"].is_null());
        c.pont_arrete();
        assert_eq!(c.vue_pc()["acces"]["adresse"], "");
        let _ = std::fs::remove_dir_all(&d);
    }
}
