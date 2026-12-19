//! Service Windows du compagnon : garde le moteur de streaming en marche dans la session ouverte.
//!
//! Supervision du moteur dans la session Windows :
//! - le moteur tourne sous le compte système, dans la session de la console : il voit aussi
//!   l'écran de verrouillage et les fenêtres d'autorisation de Windows ;
//! - il est placé dans un objet tâche « tuer à la fermeture » : si le service s'arrête ou meurt,
//!   le moteur aussi, jamais de processus orphelin ;
//! - changement de session (autre utilisateur, déconnexion) : arrêt propre puis relance dans la
//!   nouvelle session ; moteur arrêté seul : trois relances espacées puis suspension ;
//! - arrêt propre : Ctrl+C envoyé à la console du moteur par un petit processus d'aide lancé dans
//!   sa session (`accio-pc arreter-moteur <pid>`), arrêt forcé après 20 s.
//!
//! Le pont réseau (accès partout, voir `reseau`) tourne à côté, sous le compte système, en
//! session 0 : il n'a besoin que du réseau. Son état (la clé du PC dans le réseau) est dans un
//! dossier réservé au système et aux administrateurs. Relancé s'il s'arrête : 3 s plus tard,
//! puis jusqu'à 60 s s'il retombe aussitôt ; arrêté avec le service (fin de son entrée).
//!
//! Le canal de l'interface (`canal`, `coeur`) tourne sur ses fils : état du moteur, du pont, de
//! la session et de l'écran, demandes de l'interface. Ce que l'écran sait faire se relève dans
//! la session de la console (`accio-pc ecran-etat`, lancé comme les autres processus d'aide) ;
//! `session-ecran` prévient le service par un événement à la fin et au début de chaque session.
//!
//! Le canal à double certificat avec l'appli Accio PC (`collage`) tourne aussi sur ses fils :
//! presse-papiers (par un processus d'aide dans la session de la console, `presse_papiers`),
//! état du PC, modes de l'écran, code manuel d'association. Veille, verrouillage et arrêt lui
//! sont signalés par le gestionnaire de contrôle.

use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS,
    TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, TokenSessionId,
};

use windows::Win32::System::Console::{
    AttachConsole, CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessAsUserW,
    DETACHED_PROCESS, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess,
    INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, SetEvent, TerminateProcess,
    UpdateProcThreadAttribute, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};
use windows_service::service::{
    PowerEventParam, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
    ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    SessionChangeReason,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

/// Code de sortie du moteur quand Windows s'arrête : le service s'arrête avec lui
const ERREUR_ARRET_EN_COURS: u32 = 1115; // ERROR_SHUTDOWN_IN_PROGRESS
const DELAI_RELANCE: u32 = 3000;
const DELAI_RELANCE_MAX: u32 = 60_000;
const DELAI_ARRET_PROPRE: u32 = 20_000;
/// Un pont qui a tourné moins longtemps est « retombé aussitôt » : la pause double
const MARCHE_STABLE: Duration = Duration::from_secs(30);

/// Accès partout : dossier d'état du pont et port de base du moteur
pub struct ReseauService {
    pub dossier: PathBuf,
    pub base: u16,
}

/// Moteur et canal de l'interface : fichier des identifiants chiffrés du moteur, sa config étant
/// dans le même dossier ; `essai` active les observations réservées au laboratoire.
pub struct CanalService {
    pub identifiants: PathBuf,
    pub essai: bool,
    /// Profil natif explicite, isolé du registre historique. Laboratoire pour cette étape.
    pub natif: Option<PathBuf>,
}

struct Reglages {
    nom: String,
    moteur: PathBuf,
    journal: PathBuf,
    reseau: Option<ReseauService>,
    canal: CanalService,
}

static REGLAGES: OnceLock<Reglages> = OnceLock::new();
/// Événement Windows partagé avec le gestionnaire de contrôle (objet noyau, sûr entre fils)
#[derive(Clone, Copy)]
struct Evenement(HANDLE);
// SAFETY: un handle d'événement s'utilise depuis n'importe quel fil (SetEvent, Wait*).
unsafe impl Send for Evenement {}
// SAFETY: idem, aucune donnée Rust derrière le handle.
unsafe impl Sync for Evenement {}

impl Evenement {
    /// Méthode (et non accès au champ) : la fermeture du gestionnaire capture alors l'événement
    /// entier, qui est Send, et pas son handle brut
    fn declencher(&self) {
        // SAFETY: handle valide tant que `boucle` tourne ; elle l'attend avant de le fermer.
        let _ = unsafe { SetEvent(self.0) };
    }
}

define_windows_service!(entree_service, principal);

/// Point d'entrée du processus de service (`accio-pc service --nom … --moteur …`)
pub fn executer(
    nom: &str,
    moteur: &Path,
    journal: &Path,
    reseau: Option<ReseauService>,
    canal: CanalService,
) -> Result<(), String> {
    REGLAGES
        .set(Reglages {
            nom: nom.into(),
            moteur: moteur.into(),
            journal: journal.into(),
            reseau,
            canal,
        })
        .map_err(|_| "service déjà lancé")?;
    service_dispatcher::start(nom, entree_service)
        .map_err(|e| format!("répartiteur de services : {e}"))
}

fn principal(_arguments: Vec<OsString>) {
    let Some(r) = REGLAGES.get() else { return };
    if let Err(e) = boucle(r) {
        journaliser(r, &format!("Arrêt sur erreur : {e}"));
    }
}

/// Ce que le cœur du service demande au service
struct Lien {
    r: &'static Reglages,
    relancer: Evenement,
}

impl crate::coeur::Service for Lien {
    fn relever_ecran(&self) -> Result<(), String> {
        // SAFETY: fonction sans paramètre.
        let id_session = unsafe { WTSGetActiveConsoleSessionId() };
        if id_session == u32::MAX {
            return Err("aucune session à la console".into());
        }
        let jeton = jeton_pour_session(id_session)?;
        let r = lancer_aide(jeton, "ecran-etat", 15_000);
        // SAFETY: jeton ouvert ci-dessus, fermé une fois.
        let _ = unsafe { CloseHandle(jeton) };
        r
    }

    fn relancer_moteur(&self) {
        self.relancer.declencher();
    }

    fn journal(&self, ligne: &str) {
        journaliser(self.r, ligne);
    }
}

fn evenement(manuel: bool) -> Result<Evenement, String> {
    // SAFETY: événement anonyme, fermé à la fin de `boucle`.
    unsafe { CreateEventW(None, manuel, false, PCWSTR::null()) }
        .map(Evenement)
        .map_err(|e| e.to_string())
}

fn etat(state: ServiceState, accepte: ServiceControlAccept) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepte,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: u32::from(state == ServiceState::StopPending),
        wait_hint: Duration::from_secs(25),
        process_id: None,
    }
}

fn boucle(r: &'static Reglages) -> Result<(), String> {
    if r.canal.natif.is_none() {
        return Err("Configuration native requise : mettre à jour le compagnon.".into());
    }
    if crate::licence::initiale().etat != crate::licence::Etat::Libre {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dossier = exe.parent().ok_or("Emplacement du service inconnu.")?;
        let paquet = crate::mises_a_jour::PaquetVerifie::ouvrir_installe(
            dossier,
            crate::materiel::version_windows()?.build,
        )?;
        if paquet.ancien_format()
            || !paquet.manifeste().moteur_natif
            || exe != dossier.join("accio-pc.exe")
            || r.moteur != dossier.join("engine")
        {
            return Err("Le service ne correspond pas au paquet signé.".into());
        }
        paquet.verifier_version(dossier)?;
    }
    let arret = evenement(true)?;
    // Changement de session : un événement par destinataire (réarmement automatique)
    let session = evenement(false)?;
    let session_canal = evenement(false)?;
    let session_ecran = evenement(false)?;
    let relancer = evenement(false)?;
    // Veille, verrouillage, arrêt : envoyés à l'appli Accio PC par le canal à double certificat
    let evenements_pc = Arc::new(crate::collage::Evenements::default());

    let suivi = Arc::new(OnceLock::<service_control_handler::ServiceStatusHandle>::new());
    let statut_arret = Arc::clone(&suivi);
    let pc = Arc::clone(&evenements_pc);
    let gestionnaire = move |controle| match controle {
        ServiceControl::Stop | ServiceControl::Preshutdown => {
            if let Some(statut) = statut_arret.get() {
                let _ = statut.set_service_status(etat(
                    ServiceState::StopPending,
                    ServiceControlAccept::empty(),
                ));
            }
            pc.signaler("arret");
            arret.declencher();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::SessionChange(changement) => {
            match changement.reason {
                SessionChangeReason::SessionLock => pc.signaler("verrouillage"),
                SessionChangeReason::SessionUnlock => pc.signaler("deverrouillage"),
                _ => {}
            }
            session.declencher();
            session_canal.declencher();
            session_ecran.declencher();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::PowerEvent(PowerEventParam::Suspend) => {
            pc.signaler("veille");
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::PowerEvent(
            PowerEventParam::ResumeAutomatic | PowerEventParam::ResumeCritical,
        ) => {
            pc.signaler("reveil");
            session_ecran.declencher();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::PowerEvent(_) | ServiceControl::Interrogate => {
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let statut =
        service_control_handler::register(&r.nom, gestionnaire).map_err(|e| e.to_string())?;
    let _ = suivi.set(statut);
    let acceptes = ServiceControlAccept::STOP
        | ServiceControlAccept::PRESHUTDOWN
        | ServiceControlAccept::SESSION_CHANGE
        | ServiceControlAccept::POWER_EVENT;
    statut
        .set_service_status(etat(ServiceState::Running, acceptes))
        .map_err(|e| e.to_string())?;
    let _exclusivite = if r.nom == "AccioPC" {
        Some(
            crate::autonome::Exclusivite::prendre(15_000)?
                .ok_or("Passage de relais autonome expiré.")?,
        )
    } else {
        None
    };
    journaliser(r, "Service démarré");
    retirer_ecran_virtuel(r, "au démarrage du service");

    let base = r
        .reseau
        .as_ref()
        .map(|x| x.base)
        .unwrap_or_else(|| base_des_ports(r));
    // Identifiants de l'interface du moteur, pour le cœur ; la config est réécrite avant chaque
    // lancement (`surveiller`)
    let coeur = crate::coeur::Coeur::nouveau(
        crate::coeur::Config {
            racine: r
                .journal
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
            journal: r.journal.clone(),
            moteur: r.moteur.clone(),
            moteur_natif: r.canal.natif.is_some(),
            base,
            identifiants: None,
            reseau: r.reseau.is_some(),
            essai: r.canal.essai,
            autonome: false,
        },
        Box::new(Lien { r, relancer }),
    );
    let canal = crate::canal::lancer(
        Arc::new(crate::coeur::Canal(Arc::clone(&coeur))),
        crate::canal::Reglages {
            nom: crate::canal::NOM.into(),
            essai: false,
        },
        crate::canal::Objet(arret.0),
        crate::canal::Objet(session_canal.0),
    );
    let signaux = {
        let coeur = Arc::clone(&coeur);
        std::thread::spawn(move || suivre_sessions(r, &coeur, arret, session_ecran))
    };
    coeur.actualiser_ecran();
    let pont = r.reseau.as_ref().map(|reseau| {
        let coeur = Arc::clone(&coeur);
        std::thread::spawn(move || superviser_pont(r, reseau, arret, coeur))
    });

    let resultat = surveiller(r, base, [arret, session, relancer], &coeur, evenements_pc);

    // Le moteur a pu s'arrêter seul (arrêt de Windows) : le pont s'arrête aussi
    arret.declencher();
    for (fil, nom) in [
        (pont, "du pont réseau"),
        (Some(canal), "du canal"),
        (Some(signaux), "des sessions"),
    ] {
        if let Some(fil) = fil
            && fil.join().is_err()
        {
            journaliser(r, &format!("Le fil {nom} s'est arrêté sur une erreur"));
        }
    }

    journaliser(r, "Service arrêté");
    let _ = statut.set_service_status(etat(ServiceState::Stopped, ServiceControlAccept::empty()));
    // SAFETY: plus personne n'attend ces événements (le gestionnaire ne reçoit plus rien une
    // fois le service arrêté, et les fils qui les attendaient sont terminés).
    unsafe {
        // `relancer` reste ouvert : une demande `reparer` encore en cours sur son fil peut le
        // déclencher ; le processus s'arrête juste après
        for e in [arret, session, session_canal, session_ecran] {
            let _ = CloseHandle(e.0);
        }
    }
    resultat
}

/// Dossier du compagnon : `ProgramData\Accio PC`, réservé au système et aux administrateurs
pub fn dossier_accio() -> Result<PathBuf, String> {
    let d = std::env::var_os("ProgramData")
        .map(|d| Path::new(&d).join("Accio PC"))
        .ok_or("ProgramData absent")?;
    crate::dossiers::proteger(&d, crate::dossiers::SYSTEME)?;
    Ok(d)
}

/// Base des ports gardée (choisie au premier démarrage, voir `ports`) ; celle par défaut si elle
/// est illisible, et le journal le dit
fn base_des_ports(r: &Reglages) -> u16 {
    match dossier_accio().and_then(|d| crate::ports::base(&d)) {
        Ok((base, choisie)) => {
            if choisie {
                journaliser(r, &format!("Plage de ports choisie : base {base}"));
            }
            base
        }
        Err(e) => {
            journaliser(r, &format!("Plage de ports : {e} ; base par défaut"));
            crate::association::PORT_DEFAUT
        }
    }
}

/// Suit les sessions : début et fin signalés par `session-ecran`, changement de session
/// Windows (écran à relever)
fn suivre_sessions(
    r: &Reglages,
    coeur: &crate::coeur::Coeur,
    arret: Evenement,
    session: Evenement,
) {
    let signal = match crate::ecran_session::creer_signal() {
        Ok(h) => Evenement(h),
        Err(e) => {
            journaliser(r, &format!("Sessions non suivies : {e}"));
            return;
        }
    };
    let mut diffusion = None;
    let mut suivi = None;
    let mut bascule = false;
    // Au démarrage, à la fin d’une session et au retour de l’utilisateur.
    // Aucun sondage de l’Explorateur quand il n’y a rien à restaurer.
    let mut bureau = Some(std::time::Instant::now());
    let mut erreur_bureau = None;
    loop {
        if let Some(profil) = r.canal.natif.as_deref()
            && bureau.is_some_and(|date| std::time::Instant::now() >= date)
        {
            match crate::icones::reprendre(profil) {
                Ok(false) => {
                    bureau = None;
                    erreur_bureau = None;
                }
                Ok(true) => {
                    bureau = Some(std::time::Instant::now() + std::time::Duration::from_secs(5))
                }
                Err(e) => {
                    if erreur_bureau.as_ref() != Some(&e) {
                        journaliser(r, &format!("Restauration des icônes différée : {e}"));
                        erreur_bureau = Some(e);
                    }
                    bureau = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
                }
            }
        }
        if let Some(chemin) = r.canal.natif.as_ref().and_then(|_| r.moteur.parent())
            && let Some(versions) = chemin.parent()
            && versions.file_name().is_some_and(|s| s == "Versions")
        {
            // La reprise d’un téléchargement conserve le même reçu. Le renommage
            // du dossier et la fin du verrou changent la date du cache.
            let cache = versions.join("Telechargements");
            let date = (
                cache
                    .join("dernier-manifeste")
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok(),
                cache.metadata().and_then(|m| m.modified()).ok(),
                versions
                    .join("installation.json")
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok(),
            );
            // Un arrêt du processus de mise à jour libère son verrou sans
            // forcément réécrire le reçu. Dans ce cas, relire aussi à date égale.
            if bascule || suivi != Some(date) {
                let offre = crate::installation_windows::socle::actualisation::offre_installee()
                    .unwrap_or_else(|e| {
                        journaliser(r, &e);
                        Some(
                            crate::installation_windows::socle::actualisation::Offre::indisponible(
                            ),
                        )
                    });
                bascule = offre.as_ref().is_some_and(|o| o.installation);
                coeur.publier_mise_a_jour(offre);
                suivi = Some(date);
            }
        }
        let objets = [arret.0, signal.0, session.0];
        // SAFETY: trois handles valides (le signal est fermé à la sortie de la boucle).
        let attente = if suivi.is_some() || (bureau.is_some() && r.canal.natif.is_some()) {
            5000
        } else {
            INFINITE
        };
        let s = unsafe { WaitForMultipleObjects(&objets, false, attente) };
        if s == windows::Win32::Foundation::WAIT_TIMEOUT {
            continue;
        }
        match s.0.wrapping_sub(WAIT_OBJECT_0.0) {
            1 => {
                if let Some(profil) = r.canal.natif.as_deref()
                    && let Some(moteur) = profil.parent()
                {
                    match crate::ecran_session::dossier() {
                        Ok(dossier) if !crate::ecran_session::lire_session(&dossier).active => {
                            diffusion = None;
                            bureau = Some(std::time::Instant::now());
                        }
                        Ok(_) if diffusion.is_none() => {
                            match crate::installation_windows::maintenance::reserver(moteur) {
                                Ok(Some(verrou)) => diffusion = Some(verrou),
                                Ok(None) => journaliser(
                                    r,
                                    "Réservation de diffusion occupée. Verrou du moteur conservé.",
                                ),
                                Err(e) => journaliser(r, &e),
                            }
                        }
                        Err(e) => journaliser(r, &e),
                        _ => {}
                    }
                }
                coeur.lire_session();
                coeur.lire_ecran();
            }
            2 => {
                coeur.actualiser_ecran();
                bureau = Some(std::time::Instant::now());
            }
            _ => break,
        }
    }
    // SAFETY: handle créé ci-dessus, plus attendu.
    let _ = unsafe { CloseHandle(signal.0) };
}

/// Canal à double certificat (`collage`) sur le port de base − 3, de toutes les adresses du PC
/// (le pare-feu ne l'ouvre qu'au réseau local ; le pont réseau y vient par 127.0.0.1). Port
/// pris : nouvel essai toutes les 10 s. Arrêté avec le service.
fn superviser_collage(
    r: &'static Reglages,
    base: u16,
    coeur: Arc<crate::coeur::Coeur>,
    evenements: Arc<crate::collage::Evenements>,
    arret: Evenement,
) {
    let Some(port) = crate::ports::port(base, crate::collage::ECART) else {
        journaliser(r, "Collage indisponible : port invalide");
        return;
    };
    let Some(dossier) = r.canal.identifiants.parent().map(Path::to_path_buf) else {
        journaliser(r, "Collage indisponible : dossier du moteur inconnu");
        return;
    };
    let agent = match crate::presse_papiers::Agent::nouveau() {
        Ok(a) => a,
        Err(e) => {
            journaliser(r, &format!("Collage indisponible : {e}"));
            return;
        }
    };
    let hote = if let Some(natif) = &r.canal.natif {
        let moteur = loop {
            if let Some(moteur) = coeur.moteur_natif() {
                break moteur;
            }
            // SAFETY: événement conservé jusqu'à la fin de ce fil.
            if unsafe { WaitForSingleObject(arret.0, 250) }
                != windows::Win32::Foundation::WAIT_TIMEOUT
            {
                return;
            }
        };
        let resultat = (|| {
            let media = crate::ports::port(base, 9).ok_or("port média natif invalide")?;
            let hote = crate::collage::HoteService::nouveau_natif(
                coeur,
                agent,
                natif.clone(),
                moteur,
                media,
            )?;
            let certificat = dossier.join(crate::config_moteur::CERTIFICAT);
            if certificat.try_exists().map_err(|e| e.to_string())? {
                use rustls::pki_types::{CertificateDer, pem::PemObject};
                let certificat = CertificateDer::from_pem_file(&certificat)
                    .map_err(|e| format!("certificat historique illisible : {e}"))?;
                let empreinte = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &certificat);
                let mut epingle = [0; 32];
                epingle.copy_from_slice(empreinte.as_ref());
                hote.conserver_identite_historique(dossier, epingle)
            } else {
                Ok(hote)
            }
        })();
        match resultat {
            Ok(hote) => hote,
            Err(e) => {
                journaliser(r, &format!("Canal natif indisponible : {e}"));
                return;
            }
        }
    } else {
        crate::collage::HoteService::nouveau(coeur, agent, dossier)
    };
    let hote: Arc<dyn crate::collage::Hote> = Arc::new(hote);
    let mut signale = false;
    let serveur = loop {
        match crate::collage::Serveur::demarrer(
            Arc::clone(&hote),
            Arc::clone(&evenements),
            std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port)),
        ) {
            Ok(s) => break s,
            Err(e) if !signale => {
                journaliser(
                    r,
                    &format!("Collage indisponible : {e} ; nouvel essai toutes les 10 s"),
                );
                signale = true;
            }
            Err(_) => {}
        }
        // SAFETY: événement valide tant que `boucle` tourne ; elle attend ce fil avant de le fermer.
        if unsafe { WaitForSingleObject(arret.0, 10_000) } == WAIT_OBJECT_0 {
            return;
        }
    };
    let compagnon = match std::env::current_exe() {
        Ok(c) => c,
        Err(e) => {
            serveur.arreter();
            journaliser(
                r,
                &format!("Collage indisponible : exécutable introuvable : {e}"),
            );
            return;
        }
    };
    if let Err(e) = crate::pare_feu::installer_collage(&compagnon, base) {
        serveur.arreter();
        journaliser(r, &format!("Collage indisponible : {e}"));
        return;
    }
    journaliser(
        r,
        &format!(
            "Collage : à l'écoute sur le port {}",
            serveur.adresse().port()
        ),
    );
    // SAFETY: idem.
    unsafe { WaitForSingleObject(arret.0, INFINITE) };
    serveur.arreter();
    if let Err(e) = crate::pare_feu::retirer_collage(&compagnon, base) {
        journaliser(
            r,
            &format!("Retrait du pare-feu du collage impossible : {e}"),
        );
    }
}

/// Config du moteur écrite, identifiants créés s'il n'en a pas (`config_moteur`)
pub(crate) fn preparer_natif(identifiants: &Path, dossier: &Path) -> Result<(), String> {
    if !dossier.is_absolute() {
        return Err("dossier natif absolu requis".into());
    }
    let parent = dossier.parent().ok_or("parent du dossier natif absent")?;
    crate::dossiers::proteger(parent, crate::dossiers::SYSTEME)?;
    if dossier
        .try_exists()
        .map_err(|e| format!("dossier natif : {e}"))?
    {
        return crate::dossiers::proteger(dossier, crate::dossiers::SYSTEME);
    }
    let ancien = identifiants.parent().ok_or("dossier historique absent")?;
    crate::dossiers::proteger(ancien, crate::dossiers::SYSTEME)?;
    let source = source_du_profil(ancien)?;
    crate::moteur::migration_native::initialiser(dossier, &source).map(|_| ())
}

pub(crate) fn source_du_profil(ancien: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let etat = ancien.join(crate::config_moteur::FICHIER_ETAT);
    let source = if etat
        .try_exists()
        .map_err(|e| format!("registre historique : {e}"))?
    {
        crate::installation_windows::fichiers::ordinaire(&etat, false)?;
        let mut source = Vec::new();
        std::fs::File::open(etat)
            .map_err(|e| format!("registre historique : {e}"))?
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut source)
            .map_err(|e| format!("lecture du registre historique : {e}"))?;
        source
    } else {
        for fichier in [
            crate::config_moteur::CERTIFICAT,
            crate::config_moteur::CLE,
            crate::config_moteur::CLE_EN_CLAIR,
        ] {
            if ancien
                .join(fichier)
                .try_exists()
                .map_err(|e| e.to_string())?
            {
                return Err("identité historique présente sans registre des appareils".into());
            }
        }
        br#"{"root":{"named_devices":[]}}"#.to_vec()
    };
    Ok(source)
}

fn delai_apres_echecs(echecs: u32) -> Option<u32> {
    match echecs {
        0 => Some(0),
        1..=3 => Some(DELAI_RELANCE << (echecs - 1)),
        _ => None,
    }
}

enum FinMoteur {
    Arret,
    Relance,
    Panne,
}

fn surveiller(
    r: &'static Reglages,
    base: u16,
    [arret, session, relancer]: [Evenement; 3],
    coeur: &Arc<crate::coeur::Coeur>,
    evenements_pc: Arc<crate::collage::Evenements>,
) -> Result<(), String> {
    let mut resume = String::new();
    let mut echecs = 0;
    let mut sans_console = false;
    loop {
        if !coeur.licence_valide() || coeur.en_pause() {
            // Le canal de console reste ouvert pour « Reprendre ». Aucun moteur ni
            // canal téléphonique ne doit repartir lors d’un changement de session.
            // SAFETY: les événements restent détenus par la boucle du service.
            let signal = unsafe { WaitForMultipleObjects(&[arret.0, relancer.0], false, INFINITE) };
            match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => return Ok(()),
                1 => {
                    echecs = 0;
                    continue;
                }
                _ => return Err("Attente de reprise impossible.".into()),
            }
        }
        let attente = delai_apres_echecs(echecs);
        if attente.is_none() {
            journaliser(
                r,
                "Relances du moteur suspendues après quatre échecs. Réparation ou changement de session requis.",
            );
            coeur.moteur_arrete(true);
        }
        let delai = attente.map_or(INFINITE, |ms| {
            if sans_console {
                ms.max(DELAI_RELANCE)
            } else {
                ms
            }
        });
        // SÛRETÉ : les trois événements restent ouverts pendant la surveillance.
        let signal =
            unsafe { WaitForMultipleObjects(&[arret.0, relancer.0, session.0], false, delai) };
        match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => return Ok(()),
            1 | 2 => echecs = 0,
            _ if signal == windows::Win32::Foundation::WAIT_TIMEOUT => {}
            _ => return Err("Attente de relance du moteur impossible.".into()),
        }
        if !coeur.licence_valide() || coeur.en_pause() {
            coeur.moteur_arrete(false);
            continue;
        }
        // SÛRETÉ : fonction sans paramètre.
        let id_session = unsafe { WTSGetActiveConsoleSessionId() };
        sans_console = id_session == u32::MAX;
        if sans_console {
            continue;
        }
        // Config réécrite à chaque lancement : carte graphique changée, compagnon déplacé
        let preparation = match if let Some(dossier) = &r.canal.natif {
            preparer_natif(&r.canal.identifiants, dossier)
                .map(|()| (dossier.clone(), "profil natif de laboratoire".to_owned()))
        } else {
            Err("Configuration native requise.".into())
        } {
            Ok(p) => p,
            Err(e) => {
                journaliser(r, &format!("Moteur non configuré : {e}"));
                echecs += 1;
                coeur.moteur_arrete(true);
                continue;
            }
        };
        if preparation.1 != resume {
            journaliser(r, &format!("Moteur configuré : {}", preparation.1));
            resume = preparation.1;
        }
        let lance = match lancer_moteur(r, id_session, &preparation.0) {
            Ok(l) => l,
            Err(e) => {
                journaliser(r, &format!("Lancement du moteur impossible : {e}"));
                echecs += 1;
                coeur.moteur_arrete(true);
                continue;
            }
        };
        if let Some(dossier) = &r.canal.natif {
            coeur.attendre_moteur_natif(dossier.clone(), base + 1);
        } else {
            return Err("Configuration native requise.".into());
        }
        journaliser(
            r,
            &format!(
                "Moteur lancé (processus {}, session {id_session})",
                lance.pid
            ),
        );
        // Le canal distant contient l’identité et le contrôle de cette instance du moteur.
        // L’arrêter avec elle ferme aussi les accès locaux et évite un contrôle périmé.
        let arret_canal = match evenement(true) {
            Ok(signal) => signal,
            Err(erreur) => {
                arreter_moteur(r, &lance);
                lance.fermer();
                coeur.moteur_arrete(true);
                return Err(erreur);
            }
        };
        let canal = {
            let coeur = Arc::clone(coeur);
            let evenements = Arc::clone(&evenements_pc);
            std::thread::spawn(move || superviser_collage(r, base, coeur, evenements, arret_canal))
        };
        let debut = Instant::now();
        let fin = attendre(r, &lance, [arret, session, relancer], id_session);
        arret_canal.declencher();
        lance.fermer();
        let resultat = canal.join();
        // SAFETY: le serveur a fini d’utiliser cet événement.
        let _ = unsafe { CloseHandle(arret_canal.0) };
        if resultat.is_err() {
            return Err("Le canal vers le téléphone a quitté sur une erreur.".into());
        }
        coeur.moteur_arrete(false);
        // Moteur arrêté en pleine session, sans sa commande de fin : l'écran du PC ne doit pas
        // rester éteint
        retirer_ecran_virtuel(r, "après l'arrêt du moteur");
        // Une interruption juste après la sauvegarde peut précéder le signal de début.
        crate::ecran_session::signaler();
        echecs = match fin {
            FinMoteur::Arret => return Ok(()),
            FinMoteur::Relance => 0,
            FinMoteur::Panne if debut.elapsed() >= Duration::from_secs(60) => 1,
            FinMoteur::Panne => echecs + 1,
        };
    }
}

/// Filet de sécurité : l'écran virtuel encore actif hors session est retiré et les écrans du PC
/// rallumés. Par la commande de fin de session, lancée dans la session de la console : seule
/// elle peut rallumer les écrans du PC si la désactivation ne répond pas. Sans session ouverte,
/// désactivation directe.
fn retirer_ecran_virtuel(r: &Reglages, quand: &str) {
    match crate::ecran_virtuel::virtuel_actif() {
        Ok(false) => {
            let session_native = r.canal.natif.is_some()
                && crate::ecran_session::dossier()
                    .is_ok_and(|d| crate::ecran_session::lire_session(&d).active);
            if !session_native {
                return;
            }
        }
        Ok(true) => {}
        Err(e) => {
            journaliser(
                r,
                &format!("État de l'écran virtuel illisible {quand} : {e}"),
            );
            return;
        }
    }
    // SAFETY: fonction sans paramètre.
    let id_session = unsafe { WTSGetActiveConsoleSessionId() };
    let resultat = if id_session == u32::MAX {
        crate::ecran_virtuel::retirer_sans_session().map(|_| ())
    } else {
        jeton_pour_session(id_session).and_then(|jeton| {
            let commande = if r.canal.natif.is_some() {
                "session-ecran natif-restaurer"
            } else {
                "session-ecran fin"
            };
            let fin = lancer_aide(jeton, commande, 30_000);
            // SAFETY: jeton ouvert ci-dessus, fermé une fois.
            let _ = unsafe { CloseHandle(jeton) };
            fin
        })
    };
    match resultat {
        Ok(()) => journaliser(r, &format!("Écran virtuel retiré {quand}")),
        Err(e) => journaliser(
            r,
            &format!("Écran virtuel retiré {quand} avec un problème (voir session.log) : {e}"),
        ),
    }
}

/// Attend la libération de la capture puis restaure le bureau dans sa session Windows.
pub fn terminer_session_native() -> Result<(), String> {
    let r = REGLAGES.get().ok_or("service natif indisponible")?;
    let dossier = r.canal.natif.as_ref().ok_or("profil natif absent")?;
    // SAFETY: fonction sans argument.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return Err("aucune session de console".into());
    }
    let jeton = jeton_pour_session(session)?;
    let resultat = lancer_aide(
        jeton,
        &format!("session-ecran natif-fin \"{}\"", dossier.display()),
        30_000,
    );
    // SAFETY: handle possédé, fermé après la fin du processus d'aide.
    let _ = unsafe { CloseHandle(jeton) };
    resultat
}

/// Pont réseau : lancé avec le service, relancé s'il s'arrête, arrêté par l'événement `arret`.
/// En marche, il est dans `coeur.pont` (commandes de l'interface).
fn superviser_pont(
    r: &'static Reglages,
    reseau: &'static ReseauService,
    arret: Evenement,
    coeur: Arc<crate::coeur::Coeur>,
) {
    let pret = reseau
        .dossier
        .parent()
        .map_or(Ok(()), |parent| {
            crate::dossiers::proteger(parent, crate::dossiers::SYSTEME)
        })
        .and_then(|()| crate::dossiers::proteger(&reseau.dossier, crate::dossiers::SYSTEME))
        .and_then(|()| crate::reseau::chemin_exe());
    let exe = match pret {
        Ok(exe) => exe,
        Err(e) => {
            journaliser(r, &format!("Accès partout impossible : {e}"));
            return;
        }
    };
    let nom = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "pc".into());
    let mut pause = DELAI_RELANCE;
    loop {
        let debut = Instant::now();
        let c = Arc::clone(&coeur);
        let lance = crate::reseau::Pont::lancer(
            &crate::reseau::Reglages {
                exe: &exe,
                dossier: &reseau.dossier,
                nom: &nom,
                base: reseau.base,
                natif: r.canal.natif.is_some(),
            },
            // Journal : résumé seulement (ni lien de connexion, ni adresse, ni compte) ; état
            // complet au canal
            move |e| {
                journaliser(r, &format!("Accès partout : {}", e.resume()));
                c.pont_etat(e);
            },
            move |ligne| journaliser(r, ligne),
        );
        match lance {
            Ok(pont) => {
                journaliser(r, "Pont réseau lancé");
                let processus = HANDLE(pont.processus());
                if let Ok(mut place) = coeur.pont.lock() {
                    *place = Some(pont);
                }
                let objets = [arret.0, processus];
                // SAFETY: deux handles valides (le processus reste ouvert tant que le pont vit,
                // dans `coeur.pont` jusqu'à ce qu'on l'en retire ci-dessous).
                let signal = unsafe { WaitForMultipleObjects(&objets, false, INFINITE) };
                let pont = coeur.pont.lock().ok().and_then(|mut p| p.take());
                coeur.pont_arrete();
                let Some(mut pont) = pont else {
                    return;
                };
                if signal == WAIT_OBJECT_0 {
                    if let Err(e) = pont.arreter(Duration::from_secs(10)) {
                        journaliser(r, &e);
                    }
                    journaliser(r, "Pont réseau arrêté");
                    return;
                }
                // Déjà arrêté : récupère sa fin et ses dernières lignes
                let _ = pont.arreter(Duration::from_secs(1));
                if debut.elapsed() >= MARCHE_STABLE {
                    pause = DELAI_RELANCE;
                }
                journaliser(
                    r,
                    &format!(
                        "Le pont réseau s'est arrêté : relance dans {} s",
                        pause / 1000
                    ),
                );
            }
            Err(e) => journaliser(r, &format!("{e} : nouvel essai dans {} s", pause / 1000)),
        }
        // SAFETY: handle valide tant que le service tourne (`boucle` attend ce fil).
        if unsafe { WaitForSingleObject(arret.0, pause) } == WAIT_OBJECT_0 {
            return;
        }
        pause = (pause * 2).min(DELAI_RELANCE_MAX);
    }
}

struct MoteurLance {
    processus: HANDLE,
    fil: HANDLE,
    pid: u32,
    jeton: HANDLE,
    tache: HANDLE,
    journal: HANDLE,
}

impl MoteurLance {
    fn fermer(&self) {
        // SAFETY: handles ouverts par `lancer_moteur`, fermés une seule fois. Fermer la tâche
        // tue ce qui resterait du moteur (KILL_ON_JOB_CLOSE).
        unsafe {
            let _ = CloseHandle(self.fil);
            let _ = CloseHandle(self.processus);
            let _ = CloseHandle(self.jeton);
            let _ = CloseHandle(self.tache);
            let _ = CloseHandle(self.journal);
        }
    }
}

/// Attend la fin du moteur, un changement de session, une demande de relance (réparation) ou
/// l'arrêt du service. Le motif détermine si la prochaine tentative compte comme une panne.
fn attendre(
    r: &Reglages,
    m: &MoteurLance,
    [arret, session, relancer]: [Evenement; 3],
    id_session: u32,
) -> FinMoteur {
    loop {
        let objets = [arret.0, m.processus, session.0, relancer.0];
        // SAFETY: quatre handles valides.
        let signal = unsafe { WaitForMultipleObjects(&objets, false, INFINITE) };
        match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
            3 => {
                journaliser(r, "Changement d’état du moteur demandé");
                arreter_moteur(r, m);
                return FinMoteur::Relance;
            }
            2 => {
                // SAFETY: fonction sans paramètre.
                if unsafe { WTSGetActiveConsoleSessionId() } == id_session {
                    continue; // verrouillage, déverrouillage : même session, rien à faire
                }
                journaliser(
                    r,
                    "Changement de session : arrêt du moteur pour le relancer",
                );
                arreter_moteur(r, m);
                return FinMoteur::Relance;
            }
            0 => {
                journaliser(r, "Arrêt du service demandé : arrêt du moteur");
                arreter_moteur(r, m);
                return FinMoteur::Arret;
            }
            1 => {
                let mut code = 0u32;
                // SAFETY: processus terminé, code écrit dans une variable locale.
                let _ = unsafe { GetExitCodeProcess(m.processus, &mut code) };
                journaliser(r, &format!("Le moteur s'est arrêté (code {code})"));
                return if code == ERREUR_ARRET_EN_COURS {
                    FinMoteur::Arret
                } else {
                    FinMoteur::Panne
                };
            }
            _ => {
                journaliser(r, "Attente impossible : arrêt du moteur");
                arreter_moteur(r, m);
                return FinMoteur::Arret;
            }
        }
    }
}

/// Ctrl+C par le processus d'aide, puis arrêt forcé si le moteur ne s'est pas arrêté en 20 s
fn arreter_moteur(r: &Reglages, m: &MoteurLance) {
    let propre = lancer_aide_arret(m).is_ok()
        // SAFETY: handle du moteur valide.
        && unsafe { WaitForSingleObject(m.processus, DELAI_ARRET_PROPRE) } == WAIT_OBJECT_0;
    if !propre {
        journaliser(r, "Arrêt forcé du moteur");
        // SAFETY: handle du moteur valide ; le code signale un arrêt forcé du processus.
        let _ = unsafe { TerminateProcess(m.processus, 1067) };
    }
}

fn lancer_aide_arret(m: &MoteurLance) -> Result<(), String> {
    lancer_aide(m.jeton, &format!("arreter-moteur {}", m.pid), 10_000)
}

/// Lance ce même exécutable avec `arguments`, sous `jeton` (compte système dans la session
/// voulue), et attend sa fin au plus `delai` ms ; au-delà, il est arrêté
fn lancer_aide(jeton: HANDLE, arguments: &str, delai: u32) -> Result<(), String> {
    lancer_aide_avec_profil(jeton, arguments, delai, false)
}

pub(crate) fn lancer_aide_avec_profil(
    jeton: HANDLE,
    arguments: &str,
    delai: u32,
    utilisateur: bool,
) -> Result<(), String> {
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut ligne = large(&format!("\"{}\" {arguments}", exe.display()));
    let exe_w = large(&exe.to_string_lossy());
    let mut bureau = large("winsta0\\default");
    let mut demarrage = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    demarrage.lpDesktop = PWSTR(bureau.as_mut_ptr());
    let mut info = PROCESS_INFORMATION::default();
    // CreateProcessAsUser hérite sinon du profil du service, y compris pour AppData.
    let mut environnement = std::ptr::null_mut();
    if utilisateur {
        // SAFETY: jeton interactif valide, bloc alloué par Windows et libéré après la création.
        unsafe { CreateEnvironmentBlock(&mut environnement, Some(jeton), false) }
            .map_err(|e| format!("Profil utilisateur indisponible : {e}"))?;
    }
    // SAFETY: chaînes terminées par un zéro, vivantes pendant l'appel ; jeton valide.
    let creation = unsafe {
        CreateProcessAsUserW(
            Some(jeton),
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(ligne.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
            utilisateur.then_some(environnement.cast_const()),
            PCWSTR::null(),
            &demarrage,
            &mut info,
        )
    };
    if utilisateur {
        // SAFETY: bloc créé par CreateEnvironmentBlock, copié par CreateProcessAsUserW.
        let _ = unsafe { DestroyEnvironmentBlock(environnement) };
    }
    creation.map_err(|e| format!("processus d'aide : {e}"))?;
    let mut code = 1u32;
    // SAFETY: handles rendus par CreateProcessAsUserW, fermés ici.
    let fini = unsafe {
        let fini = WaitForSingleObject(info.hProcess, delai) == WAIT_OBJECT_0;
        if fini {
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
        } else {
            let _ = TerminateProcess(info.hProcess, 1);
        }
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
        fini
    };
    match (fini, code) {
        (false, _) => Err(format!(
            "processus d'aide ({arguments}) sans réponse en {} s, arrêté",
            delai / 1000
        )),
        (true, 0) => Ok(()),
        (true, code) => Err(format!("processus d'aide ({arguments}) : code {code}")),
    }
}

/// Processus d'aide : Ctrl+C à la console du moteur (`accio-pc arreter-moteur <pid>`)
pub fn envoyer_ctrl_c(pid: u32) -> Result<(), String> {
    // SAFETY: appels sans pointeur ; ce processus n'a pas de console à lui (DETACHED_PROCESS).
    unsafe {
        AttachConsole(pid).map_err(|e| format!("console du moteur : {e}"))?;
        SetConsoleCtrlHandler(None, true).map_err(|e| e.to_string())?;
        GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0).map_err(|e| format!("Ctrl+C : {e}"))?;
    }
    Ok(())
}

fn lancer_moteur(r: &Reglages, id_session: u32, config: &Path) -> Result<MoteurLance, String> {
    let jeton = jeton_pour_session(id_session)?;
    let moniteur = match relever_cible_native(jeton, config) {
        Ok(nom) => nom,
        Err(e) => {
            // SAFETY: jeton ouvert ici, aucun processus n'a encore été lancé.
            let _ = unsafe { CloseHandle(jeton) };
            return Err(e);
        }
    };
    let tache = match tache_moteur() {
        Ok(t) => t,
        Err(e) => {
            // SAFETY: jeton ouvert ci-dessus.
            let _ = unsafe { CloseHandle(jeton) };
            return Err(e);
        }
    };
    let journal = match journal_moteur(r) {
        Ok(j) => j,
        Err(e) => {
            // SAFETY: idem.
            unsafe {
                let _ = CloseHandle(jeton);
                let _ = CloseHandle(tache);
            }
            return Err(e);
        }
    };
    match creer_processus(r, config, &moniteur, jeton, tache, journal) {
        Ok((processus, fil, pid)) => Ok(MoteurLance {
            processus,
            fil,
            pid,
            jeton,
            tache,
            journal,
        }),
        Err(e) => {
            // SAFETY: idem.
            unsafe {
                let _ = CloseHandle(jeton);
                let _ = CloseHandle(tache);
                let _ = CloseHandle(journal);
            }
            Err(e)
        }
    }
}

fn relever_cible_native(jeton: HANDLE, dossier: &Path) -> Result<String, String> {
    let fichier = dossier.join("capture-session.json");
    if fichier.try_exists().map_err(|e| e.to_string())? {
        std::fs::remove_file(&fichier).map_err(|e| format!("ancienne cible native : {e}"))?;
    }
    lancer_aide(
        jeton,
        &format!(
            "session-ecran cible telquel --sortie \"{}\"",
            fichier.display()
        ),
        15_000,
    )?;
    let texte = std::fs::read(&fichier).map_err(|e| format!("cible native : {e}"))?;
    let cible: serde_json::Value =
        serde_json::from_slice(&texte).map_err(|_| "cible native illisible")?;
    let nom = cible["moniteur"]
        .as_str()
        .ok_or("nom de cible native absent")?;
    if !nom
        .strip_prefix(r"\\.\DISPLAY")
        .is_some_and(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("cible native invalide".into());
    }
    Ok(nom.to_owned())
}

/// Jeton du service (compte système) placé dans la session de la console
pub(crate) fn jeton_pour_session(id_session: u32) -> Result<HANDLE, String> {
    let mut propre = HANDLE::default();
    let mut jeton = HANDLE::default();
    // SAFETY: pseudo-handle du processus courant ; sorties dans des variables locales.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut propre,
        )
        .map_err(|e| format!("jeton du service : {e}"))?;
        let dup = DuplicateTokenEx(
            propre,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut jeton,
        );
        let _ = CloseHandle(propre);
        dup.map_err(|e| format!("copie du jeton : {e}"))?;
        if let Err(e) = SetTokenInformation(
            jeton,
            TokenSessionId,
            (&raw const id_session).cast::<c_void>(),
            size_of::<u32>() as u32,
        ) {
            let _ = CloseHandle(jeton);
            return Err(format!("session du jeton : {e}"));
        }
    }
    Ok(jeton)
}

/// Objet tâche : le moteur meurt avec lui ; ses propres enfants peuvent en sortir (BREAKAWAY_OK)
fn tache_moteur() -> Result<HANDLE, String> {
    // SAFETY: tâche anonyme ; structure de limites à la bonne taille.
    unsafe {
        let tache =
            CreateJobObjectW(None, PCWSTR::null()).map_err(|e| format!("objet tâche : {e}"))?;
        let mut limites = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limites.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if let Err(e) = SetInformationJobObject(
            tache,
            JobObjectExtendedLimitInformation,
            (&raw const limites).cast::<c_void>(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) {
            let _ = CloseHandle(tache);
            return Err(format!("limites de l'objet tâche : {e}"));
        }
        Ok(tache)
    }
}

/// Sortie du moteur, héritée par lui seul (liste de handles explicite)
fn journal_moteur(r: &Reglages) -> Result<HANDLE, String> {
    use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    let tube = crate::journal::sortie(r.journal.with_file_name("moteur-sortie.log"))
        .map_err(|e| format!("Sortie du moteur : {e}"))?;
    // SÛRETÉ : le tube possède ce handle et la liste d’héritage est explicite.
    unsafe {
        SetHandleInformation(
            HANDLE(tube.as_raw_handle()),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAG_INHERIT,
        )
    }
    .map_err(|e| format!("Héritage du journal : {e}"))?;
    Ok(HANDLE(tube.into_raw_handle()))
}

/// Bloc UTF-16 propre au processus enfant. Les anciens moteurs ignorent cette variable.
fn environnement_moteur(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
    journal: &Path,
) -> Vec<u16> {
    const NOM: &str = "ACCIO_JOURNAL_CONNEXION";
    let mut entrees = Vec::new();
    for (cle, valeur) in variables {
        if !cle.eq_ignore_ascii_case(NOM) {
            entrees.push((cle, valeur));
        }
    }
    entrees.push((NOM.into(), journal.as_os_str().to_owned()));
    entrees.sort_by_cached_key(|(cle, _)| cle.to_string_lossy().to_uppercase());
    let mut bloc = Vec::new();
    for (cle, valeur) in entrees {
        bloc.extend(cle.encode_wide());
        bloc.push(u16::from(b'='));
        bloc.extend(valeur.encode_wide());
        bloc.push(0);
    }
    bloc.push(0);
    bloc
}

/// Environnement intégré explicite : aucune option native héritée du compte du service.
fn environnement_natif(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
    dossier: &Path,
    moniteur: &str,
    journal: &Path,
    compagnon: &Path,
    administration: u16,
) -> Vec<u16> {
    let mut variables: Vec<_> = variables
        .into_iter()
        .filter(|(k, _)| {
            let k = k.to_string_lossy().to_ascii_uppercase();
            !k.starts_with("PUNKTFUNK_") && !k.starts_with("ACCIO_")
        })
        .collect();
    for (cle, valeur) in [
        ("ACCIO_EMBEDDED", "1"),
        ("PUNKTFUNK_CAPTURE_CONTEXT", "session-user"),
        ("PUNKTFUNK_CAPTURE_MONITOR", moniteur),
        ("PUNKTFUNK_NO_VIRTUAL_MOUSE", "1"),
        ("PUNKTFUNK_NO_AUDIO_MINT", "1"),
        ("PUNKTFUNK_NO_MIC_INSTALL", "1"),
        ("PUNKTFUNK_PAD_AUDIO", "0"),
        ("PUNKTFUNK_AUDIO_OUTPUT_MODE", "follow_default"),
        ("PUNKTFUNK_SOURCE", "virtual"),
    ]
    .into_iter()
    .chain(crate::moteur::natif::ENCODAGE)
    {
        variables.push((cle.into(), valeur.into()));
    }
    variables.push((
        "PUNKTFUNK_CONFIG_DIR".into(),
        dossier.as_os_str().to_owned(),
    ));
    variables.push((
        "ACCIO_SESSION_HELPER".into(),
        compagnon.as_os_str().to_owned(),
    ));
    variables.push((
        "ACCIO_NATIVE_ADMIN_PORT".into(),
        administration.to_string().into(),
    ));
    environnement_moteur(variables, journal)
}

/// Création dans la session de la console, avec liste stricte de handles hérités.
fn creer_processus(
    r: &Reglages,
    config: &Path,
    moniteur: &str,
    jeton: HANDLE,
    tache: HANDLE,
    journal: HANDLE,
) -> Result<(HANDLE, HANDLE, u32), String> {
    let chemin = r.moteur.join("punktfunk-host.exe");
    let exe = large(&chemin.to_string_lossy());
    let dossier = large(&r.moteur.to_string_lossy());
    let mut ligne = {
        let base = r
            .reseau
            .as_ref()
            .map(|r| r.base)
            .unwrap_or_else(|| base_des_ports(r));
        let admin = crate::ports::port(base, 1).ok_or("port administratif natif invalide")?;
        let media = crate::ports::port(base, 9).ok_or("port média natif invalide")?;
        large(&format!(
            "\"{}\" serve --mgmt-bind 127.0.0.1:{admin} --native-port {media}",
            chemin.display()
        ))
    };
    let environnement = {
        let base = r
            .reseau
            .as_ref()
            .map(|r| r.base)
            .unwrap_or_else(|| base_des_ports(r));
        let administration =
            crate::ports::port(base, 1).ok_or("port administratif natif invalide")?;
        environnement_natif(
            std::env::vars_os(),
            config,
            moniteur,
            &r.journal,
            &std::env::current_exe().map_err(|e| e.to_string())?,
            administration,
        )
    };
    let mut bureau = large("winsta0\\default");

    // Deux attributs : handles hérités (le journal seulement) et objet tâche
    let mut taille = 0usize;
    // SAFETY: premier appel pour connaître la taille (il échoue exprès).
    let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut taille) };
    let mut tampon = vec![0u8; taille];
    let liste = LPPROC_THREAD_ATTRIBUTE_LIST(tampon.as_mut_ptr().cast());
    let heritables = [journal];
    let taches = [tache];
    // SAFETY: tampon de la taille demandée ; valeurs vivantes jusqu'à CreateProcessAsUserW.
    unsafe {
        InitializeProcThreadAttributeList(Some(liste), 2, None, &mut taille)
            .map_err(|e| e.to_string())?;
        UpdateProcThreadAttribute(
            liste,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(heritables.as_ptr().cast()),
            size_of_val(&heritables),
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
        UpdateProcThreadAttribute(
            liste,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            Some(taches.as_ptr().cast()),
            size_of_val(&taches),
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    }
    let mut demarrage = STARTUPINFOEXW::default();
    demarrage.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    demarrage.StartupInfo.lpDesktop = PWSTR(bureau.as_mut_ptr());
    demarrage.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    demarrage.StartupInfo.hStdOutput = journal;
    demarrage.StartupInfo.hStdError = journal;
    demarrage.lpAttributeList = liste;
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: chaînes terminées par un zéro ; structure étendue et liste d'attributs valides.
    let cree = unsafe {
        CreateProcessAsUserW(
            Some(jeton),
            PCWSTR(exe.as_ptr()),
            Some(PWSTR(ligne.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
            Some(environnement.as_ptr().cast()),
            PCWSTR(dossier.as_ptr()),
            (&raw const demarrage).cast::<STARTUPINFOW>(),
            &mut info,
        )
    };
    // SAFETY: liste initialisée ci-dessus, libérée une fois.
    unsafe { windows::Win32::System::Threading::DeleteProcThreadAttributeList(liste) };
    cree.map_err(|e| format!("CreateProcessAsUser : {e}"))?;
    Ok((info.hProcess, info.hThread, info.dwProcessId))
}

fn large(texte: &str) -> Vec<u16> {
    OsStr::new(texte)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn journaliser(r: &Reglages, message: &str) {
    // SAFETY: fonction sans paramètre d'entrée.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let ligne = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {message}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    let _ = crate::journal::ecrire(&r.journal, ligne.as_bytes());
}

// --- Installation et retrait (droits d'administrateur) ---

/// Crée et démarre le service, sous le compte système, avec ce même exécutable
pub fn installer(
    nom: &str,
    affichage: &str,
    moteur: &Path,
    journal: &Path,
    reseau: Option<&ReseauService>,
    canal: &CanalService,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let info = configuration_installation(&InstallationService {
        nom,
        affichage,
        executable: &exe,
        moteur,
        journal,
        reseau,
        canal,
        automatique: false,
    });
    creer(&info)
}

/// Paramètres explicites : le service installé utilise la copie protégée du socle.
pub struct InstallationService<'a> {
    pub nom: &'a str,
    pub affichage: &'a str,
    pub executable: &'a Path,
    pub moteur: &'a Path,
    pub journal: &'a Path,
    pub reseau: Option<&'a ReseauService>,
    pub canal: &'a CanalService,
    pub automatique: bool,
}

pub fn configuration_installation(p: &InstallationService<'_>) -> ServiceInfo {
    let InstallationService {
        nom,
        affichage,
        executable,
        moteur,
        journal,
        reseau,
        canal,
        automatique,
    } = p;
    let mut arguments: Vec<OsString> = vec![
        "service".into(),
        "--nom".into(),
        nom.into(),
        "--moteur".into(),
        moteur.into(),
        "--journal".into(),
        journal.into(),
    ];
    if let Some(reseau) = reseau {
        arguments.extend([
            "--reseau".into(),
            reseau.dossier.clone().into(),
            "--base".into(),
            reseau.base.to_string().into(),
        ]);
    }
    arguments.extend(["--identifiants".into(), canal.identifiants.clone().into()]);
    if let Some(dossier) = &canal.natif {
        arguments.extend(["--natif".into(), dossier.clone().into()]);
    }
    if canal.essai {
        arguments.push("--essai".into());
    }
    ServiceInfo {
        name: nom.into(),
        display_name: affichage.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: if *automatique {
            ServiceStartType::AutoStart
        } else {
            ServiceStartType::OnDemand
        },
        error_control: ServiceErrorControl::Normal,
        executable_path: executable.to_path_buf(),
        launch_arguments: arguments,
        dependencies: vec![],
        account_name: None,
        account_password: None,
    }
}

pub(crate) fn configurer_recuperation(
    service: &windows_service::service::Service,
) -> Result<(), String> {
    use windows_service::service::{
        ServiceAction, ServiceActionType, ServiceFailureActions, ServiceFailureResetPeriod,
    };
    let actions = [
        (ServiceActionType::Restart, 3),
        (ServiceActionType::Restart, 15),
        (ServiceActionType::None, 0),
    ]
    .map(|(action_type, secondes)| ServiceAction {
        action_type,
        delay: Duration::from_secs(secondes),
    });
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(3600)),
            reboot_msg: None,
            command: None,
            actions: Some(actions.to_vec()),
        })
        .map_err(|e| erreur_systeme("Récupération du service après un arrêt brutal", e))
}

pub fn creer(info: &ServiceInfo) -> Result<(), String> {
    let gestionnaire = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("gestionnaire de services (droits d'administrateur ?) : {e}"))?;
    let service = gestionnaire
        .create_service(
            info,
            ServiceAccess::START
                | ServiceAccess::QUERY_STATUS
                | ServiceAccess::CHANGE_CONFIG
                | ServiceAccess::DELETE,
        )
        .map_err(|e| erreur_systeme("Création du service", e))?;
    if let Err(e) = configurer_recuperation(&service) {
        service
            .delete()
            .map_err(|retrait| format!("{e} ; retrait du service : {retrait}"))?;
        return Err(e);
    }
    service
        .start::<&OsStr>(&[])
        .map_err(|e| erreur_systeme("Démarrage du service", e))?;
    attendre_etat(&service, ServiceState::Running, Duration::from_secs(30))
}

pub fn erreur_systeme(contexte: &str, e: windows_service::Error) -> String {
    match e {
        windows_service::Error::Winapi(cause) => format!("{contexte} : {cause}"),
        autre => format!("{contexte} : {autre}"),
    }
}

pub fn absent(e: &windows_service::Error) -> bool {
    matches!(e, windows_service::Error::Winapi(cause) if cause.raw_os_error() == Some(1060))
}

pub fn attendre_etat(
    service: &windows_service::service::Service,
    cible: ServiceState,
    delai: Duration,
) -> Result<(), String> {
    let debut = Instant::now();
    loop {
        let etat = service
            .query_status()
            .map_err(|e| erreur_systeme("État du service", e))?;
        if etat.current_state == cible {
            return Ok(());
        }
        if debut.elapsed() >= delai {
            return Err("Délai de changement d'état du service dépassé.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Arrête (en attendant l'arrêt du moteur) puis supprime le service
pub fn retirer(nom: &str) -> Result<(), String> {
    let gestionnaire = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("gestionnaire de services : {e}"))?;
    let service = match gestionnaire.open_service(
        nom,
        ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        Err(e) if absent(&e) => return Ok(()),
        Err(e) => return Err(erreur_systeme("Ouverture du service à retirer", e)),
    };
    if service
        .query_status()
        .map_err(|e| e.to_string())?
        .current_state
        != ServiceState::Stopped
    {
        service
            .stop()
            .map_err(|e| erreur_systeme("Arrêt du service", e))?;
        attendre_etat(&service, ServiceState::Stopped, Duration::from_secs(30))?;
    }
    service
        .delete()
        .map_err(|e| erreur_systeme("Suppression du service", e))
}

#[cfg(test)]
mod tests_installation {
    #[test]
    #[ignore = "banc natif explicite sous SYSTEM, dans la session de console"]
    fn flux_natif_console() {
        use super::*;
        use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        use windows::Win32::System::Threading::GetCurrentProcessId;
        assert_eq!(std::env::var("ACCIO_NATIVE_HOST_TEST").as_deref(), Ok("1"));
        let mut session = 0;
        // SAFETY: identifiant du processus courant, sortie locale valide.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.expect("session");
        // SAFETY: lecture sans argument.
        let console = unsafe { WTSGetActiveConsoleSessionId() };
        assert!(console != 0 && console != u32::MAX);
        if session == 0 {
            let jeton = jeton_pour_session(console).expect("jeton de la console");
            let resultat = lancer_aide(
                jeton,
                "service::tests_installation::flux_natif_console --exact --ignored --nocapture --test-threads=1",
                75_000,
            );
            // SAFETY: handle possédé, fermé après la fin du processus d'aide.
            let _ = unsafe { CloseHandle(jeton) };
            resultat.expect("banc natif dans la console");
        } else {
            assert_eq!(session, console);
            let script = std::env::var_os("ACCIO_NATIVE_HOST_SCRIPT").expect("script explicite");
            let rapport = std::env::var_os("ACCIO_NATIVE_HOST_REPORT").expect("rapport explicite");
            let ecran = std::env::var_os("ACCIO_NATIVE_HOST_SCREEN").expect("écran explicite");
            let sortie = crate::processus::executer(
                Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe"),
                &[
                    OsStr::new("-NoProfile"),
                    OsStr::new("-File"),
                    &script,
                    OsStr::new("-Rapport"),
                    &rapport,
                    OsStr::new("-Ecran"),
                    &ecran,
                ],
                Duration::from_secs(65),
            )
            .expect("script de flux");
            assert_eq!(
                sortie.code,
                0,
                "{}",
                String::from_utf8_lossy(&sortie.stderr)
            );
        }
    }

    #[test]
    fn relances_bornees_apres_des_crashs() {
        let suite: Vec<_> = (0..6).map(super::delai_apres_echecs).collect();
        assert_eq!(
            suite,
            [Some(0), Some(3000), Some(6000), Some(12000), None, None]
        );
    }

    #[test]
    fn le_moteur_recoit_le_journal_de_son_service() {
        let bloc = super::environnement_moteur(
            [
                ("aCcIo_JoUrNaL_cOnNeXiOn".into(), "ancien".into()),
                ("Path".into(), "outils".into()),
            ],
            std::path::Path::new(r"C:\Essai privé\service.log"),
        );
        let attendu = "ACCIO_JOURNAL_CONNEXION=C:\\Essai privé\\service.log\0Path=outils\0\0";
        assert_eq!(String::from_utf16(&bloc).unwrap(), attendu);
    }

    #[test]
    fn le_service_natif_ignore_les_options_et_secrets_herites() {
        let bloc = super::environnement_natif(
            [
                ("Path".into(), "outils".into()),
                ("pUnKtFuNk_MGMT_TOKEN".into(), "secret hérité".into()),
                ("PUNKTFUNK_NO_PAIRING".into(), "1".into()),
                ("accio_embedded".into(), "0".into()),
            ],
            std::path::Path::new(r"C:\Essai privé\natif"),
            r"\\.\DISPLAY12",
            std::path::Path::new(r"C:\Essai privé\service.log"),
            std::path::Path::new(r"C:\Essai privé\accio-pc.exe"),
            48990,
        );
        let texte = String::from_utf16(&bloc).unwrap();
        assert!(texte.ends_with("\0\0"));
        let entrees: Vec<_> = texte.split('\0').filter(|e| !e.is_empty()).collect();
        assert!(entrees.contains(&"Path=outils"));
        assert!(entrees.contains(&"ACCIO_EMBEDDED=1"));
        assert!(entrees.contains(&r"PUNKTFUNK_CONFIG_DIR=C:\Essai privé\natif"));
        assert!(entrees.contains(&r"PUNKTFUNK_CAPTURE_MONITOR=\\.\DISPLAY12"));
        assert!(entrees.contains(&"PUNKTFUNK_CAPTURE_CONTEXT=session-user"));
        assert!(entrees.contains(&"PUNKTFUNK_VBV_FRAMES=4"));
        assert!(entrees.contains(&"PUNKTFUNK_NVENC_CLOCK_BOOST=1"));
        assert!(entrees.contains(&"PUNKTFUNK_NVENC_PRESET=4"));
        assert!(!texte.contains("MGMT_TOKEN"));
        assert!(!texte.contains("NO_PAIRING"));
        assert!(!texte.contains("secret hérité"));
        let noms: std::collections::BTreeSet<_> = entrees
            .iter()
            .map(|e| e.split_once('=').unwrap().0.to_ascii_uppercase())
            .collect();
        assert_eq!(noms.len(), entrees.len());
    }

    #[test]
    fn retrait_absent_est_idempotent() {
        super::retirer("AccioPCServiceAbsentTestUnitaire")
            .expect("le retrait d'un service absent doit réussir");
    }
}
