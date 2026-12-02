//! Service Windows du compagnon : garde le moteur de streaming en marche dans la session ouverte.
//!
//! Même conception que le service de Sunshine (`tools/sunshinesvc.cpp`, v2026.914.233613) :
//! - le moteur tourne sous le compte système, dans la session de la console : il voit aussi
//!   l'écran de verrouillage et les fenêtres d'autorisation de Windows ;
//! - il est placé dans un objet tâche « tuer à la fermeture » : si le service s'arrête ou meurt,
//!   le moteur aussi, jamais de processus orphelin ;
//! - changement de session (autre utilisateur, déconnexion) : arrêt propre puis relance dans la
//!   nouvelle session ; moteur arrêté seul : relance 3 s plus tard ;
//! - arrêt propre : Ctrl+C envoyé à la console du moteur par un petit processus d'aide lancé dans
//!   sa session (`accio-pc arreter-moteur <pid>`), arrêt forcé après 20 s.
//!
//! Le pont réseau (accès partout, voir `reseau`) tourne à côté, sous le compte système, en
//! session 0 : il n'a besoin que du réseau. Son état (la clé du PC dans le réseau) est dans un
//! dossier réservé au système et aux administrateurs. Relancé s'il s'arrête : 3 s plus tard,
//! puis jusqu'à 60 s s'il retombe aussitôt ; arrêté avec le service (fin de son entrée).

use std::ffi::{OsStr, OsString, c_void};
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    DuplicateTokenEx, SECURITY_ATTRIBUTES, SecurityImpersonation, SetTokenInformation,
    TOKEN_ALL_ACCESS, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, TokenSessionId,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ,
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
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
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

struct Reglages {
    nom: String,
    moteur: PathBuf,
    journal: PathBuf,
    reseau: Option<ReseauService>,
}

static REGLAGES: OnceLock<Reglages> = OnceLock::new();
/// Lignes du journal écrites une à la fois (le service et le fil du pont y écrivent)
static JOURNAL: Mutex<()> = Mutex::new(());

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
) -> Result<(), String> {
    REGLAGES
        .set(Reglages {
            nom: nom.into(),
            moteur: moteur.into(),
            journal: journal.into(),
            reseau,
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

fn boucle(r: &'static Reglages) -> Result<(), String> {
    // SAFETY: événements anonymes, fermés à la fin de la fonction.
    let arret = Evenement(
        unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(|e| e.to_string())?,
    );
    // SAFETY: idem (réarmement automatique).
    let session = Evenement(
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(|e| e.to_string())?,
    );

    let gestionnaire = move |controle| match controle {
        ServiceControl::Stop | ServiceControl::Preshutdown => {
            arret.declencher();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::SessionChange(_) => {
            session.declencher();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let statut =
        service_control_handler::register(&r.nom, gestionnaire).map_err(|e| e.to_string())?;
    let etat = |state, accepte| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepte,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(25),
        process_id: None,
    };
    let acceptes = ServiceControlAccept::STOP
        | ServiceControlAccept::PRESHUTDOWN
        | ServiceControlAccept::SESSION_CHANGE;
    statut
        .set_service_status(etat(ServiceState::Running, acceptes))
        .map_err(|e| e.to_string())?;
    journaliser(r, "Service démarré");
    retirer_ecran_virtuel(r, "au démarrage du service");

    let pont = r
        .reseau
        .as_ref()
        .map(|reseau| std::thread::spawn(move || superviser_pont(r, reseau, arret)));

    let resultat = surveiller(r, arret, session);

    // Le moteur a pu s'arrêter seul (arrêt de Windows) : le pont s'arrête aussi
    arret.declencher();
    if let Some(fil) = pont
        && fil.join().is_err()
    {
        journaliser(r, "Le fil du pont réseau s'est arrêté sur une erreur");
    }

    let _ = statut.set_service_status(etat(ServiceState::Stopped, ServiceControlAccept::empty()));
    // SAFETY: plus personne n'attend ces événements (le gestionnaire ne reçoit plus rien une
    // fois le service arrêté).
    unsafe {
        let _ = CloseHandle(arret.0);
        let _ = CloseHandle(session.0);
    }
    journaliser(r, "Service arrêté");
    resultat
}

fn surveiller(r: &Reglages, arret: Evenement, session: Evenement) -> Result<(), String> {
    loop {
        // Pause avant chaque (re)lancement ; l'arrêt du service l'interrompt
        // SAFETY: handle valide pendant toute la boucle.
        if unsafe { WaitForSingleObject(arret.0, DELAI_RELANCE) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        // SAFETY: fonction sans paramètre.
        let id_session = unsafe { WTSGetActiveConsoleSessionId() };
        if id_session == u32::MAX {
            continue; // personne devant la console (transition) : on réessaie
        }
        let lance = match lancer_moteur(r, id_session) {
            Ok(l) => l,
            Err(e) => {
                journaliser(r, &format!("Lancement du moteur impossible : {e}"));
                continue;
            }
        };
        journaliser(
            r,
            &format!(
                "Moteur lancé (processus {}, session {id_session})",
                lance.pid
            ),
        );
        let arreter_service = attendre(r, &lance, arret, session, id_session);
        lance.fermer();
        // Moteur arrêté en pleine session, sans sa commande de fin : l'écran du PC ne doit pas
        // rester éteint
        retirer_ecran_virtuel(r, "après l'arrêt du moteur");
        if arreter_service {
            return Ok(());
        }
    }
}

/// Filet de sécurité : l'écran virtuel encore actif hors session est retiré et les écrans du PC
/// rallumés. Par la commande de fin de session, lancée dans la session de la console : seule
/// elle peut rallumer les écrans du PC si la désactivation ne répond pas. Sans session ouverte,
/// désactivation directe.
fn retirer_ecran_virtuel(r: &Reglages, quand: &str) {
    match crate::ecran_virtuel::virtuel_actif() {
        Ok(false) => return,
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
            let fin = lancer_aide(jeton, "session-ecran fin", 30_000);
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

/// Pont réseau : lancé avec le service, relancé s'il s'arrête, arrêté par l'événement `arret`
fn superviser_pont(r: &'static Reglages, reseau: &'static ReseauService, arret: Evenement) {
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
        let lance = crate::reseau::Pont::lancer(
            &crate::reseau::Reglages {
                exe: &exe,
                dossier: &reseau.dossier,
                nom: &nom,
                base: reseau.base,
            },
            // Résumé seulement : ni lien de connexion, ni adresse, ni compte
            move |e| journaliser(r, &format!("Accès partout : {}", e.resume())),
            move |ligne| journaliser(r, ligne),
        );
        match lance {
            Ok(mut pont) => {
                journaliser(r, "Pont réseau lancé");
                let objets = [arret.0, HANDLE(pont.processus())];
                // SAFETY: deux handles valides (le processus reste ouvert tant que `pont` vit).
                let signal = unsafe { WaitForMultipleObjects(&objets, false, INFINITE) };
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

/// Attend la fin du moteur, un changement de session ou l'arrêt du service. Vrai : arrêter le service.
fn attendre(
    r: &Reglages,
    m: &MoteurLance,
    arret: Evenement,
    session: Evenement,
    id_session: u32,
) -> bool {
    loop {
        let objets = [arret.0, m.processus, session.0];
        // SAFETY: trois handles valides.
        let signal = unsafe { WaitForMultipleObjects(&objets, false, INFINITE) };
        match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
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
                return false;
            }
            0 => {
                journaliser(r, "Arrêt du service demandé : arrêt du moteur");
                arreter_moteur(r, m);
                return true;
            }
            1 => {
                let mut code = 0u32;
                // SAFETY: processus terminé, code écrit dans une variable locale.
                let _ = unsafe { GetExitCodeProcess(m.processus, &mut code) };
                journaliser(r, &format!("Le moteur s'est arrêté (code {code})"));
                return code == ERREUR_ARRET_EN_COURS;
            }
            _ => {
                journaliser(r, "Attente impossible : arrêt du moteur");
                arreter_moteur(r, m);
                return true;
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
        // SAFETY: handle du moteur valide ; ERROR_PROCESS_ABORTED comme le service de Sunshine.
        let _ = unsafe { TerminateProcess(m.processus, 1067) };
    }
}

fn lancer_aide_arret(m: &MoteurLance) -> Result<(), String> {
    lancer_aide(m.jeton, &format!("arreter-moteur {}", m.pid), 10_000)
}

/// Lance ce même exécutable avec `arguments`, sous `jeton` (compte système dans la session
/// voulue), et attend sa fin au plus `delai` ms ; au-delà, il est arrêté
fn lancer_aide(jeton: HANDLE, arguments: &str, delai: u32) -> Result<(), String> {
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
    // SAFETY: chaînes terminées par un zéro, vivantes pendant l'appel ; jeton valide.
    unsafe {
        CreateProcessAsUserW(
            Some(jeton),
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(ligne.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
            None,
            PCWSTR::null(),
            &demarrage,
            &mut info,
        )
    }
    .map_err(|e| format!("processus d'aide : {e}"))?;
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

fn lancer_moteur(r: &Reglages, id_session: u32) -> Result<MoteurLance, String> {
    let jeton = jeton_pour_session(id_session)?;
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
    match creer_processus(r, jeton, tache, journal) {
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

/// Jeton du service (compte système) placé dans la session de la console
fn jeton_pour_session(id_session: u32) -> Result<HANDLE, String> {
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
    let chemin = large(
        &r.journal
            .with_file_name("moteur-sortie.log")
            .to_string_lossy(),
    );
    let securite = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    // SAFETY: chemin terminé par un zéro ; attributs valides pendant l'appel.
    unsafe {
        CreateFileW(
            PCWSTR(chemin.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ,
            Some(&securite),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| format!("sortie du moteur : {e}"))
}

fn creer_processus(
    r: &Reglages,
    jeton: HANDLE,
    tache: HANDLE,
    journal: HANDLE,
) -> Result<(HANDLE, HANDLE, u32), String> {
    let exe = large(&r.moteur.join("sunshine.exe").to_string_lossy());
    let dossier = large(&r.moteur.to_string_lossy());
    let mut ligne = large(&format!("\"{}\"", r.moteur.join("sunshine.exe").display()));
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
            None,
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
    let _verrou = JOURNAL.lock();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&r.journal)
    {
        let _ = f.write_all(ligne.as_bytes());
    }
}

// --- Installation et retrait (droits d'administrateur) ---

/// Crée et démarre le service, sous le compte système, avec ce même exécutable
pub fn installer(
    nom: &str,
    affichage: &str,
    moteur: &Path,
    journal: &Path,
    reseau: Option<&ReseauService>,
) -> Result<(), String> {
    let gestionnaire = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("gestionnaire de services (droits d'administrateur ?) : {e}"))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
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
    let info = ServiceInfo {
        name: nom.into(),
        display_name: affichage.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe,
        launch_arguments: arguments,
        dependencies: vec![],
        account_name: None, // compte système
        account_password: None,
    };
    let service = gestionnaire
        .create_service(&info, ServiceAccess::START | ServiceAccess::QUERY_STATUS)
        .map_err(|e| format!("création du service : {e}"))?;
    service
        .start::<&OsStr>(&[])
        .map_err(|e| format!("démarrage du service : {e}"))
}

/// Arrête (en attendant l'arrêt du moteur) puis supprime le service
pub fn retirer(nom: &str) -> Result<(), String> {
    let gestionnaire = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("gestionnaire de services : {e}"))?;
    let service = gestionnaire
        .open_service(
            nom,
            ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
        )
        .map_err(|e| format!("service {nom} : {e}"))?;
    if service
        .query_status()
        .map_err(|e| e.to_string())?
        .current_state
        != ServiceState::Stopped
    {
        let _ = service.stop();
        for _ in 0..60 {
            if service
                .query_status()
                .map_err(|e| e.to_string())?
                .current_state
                == ServiceState::Stopped
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    service
        .delete()
        .map_err(|e| format!("suppression du service : {e}"))
}
