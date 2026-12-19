//! Canal entre le service et l'interface (contrat : `docs/canal.md`).
//!
//! Tube nommé local, en mode message, plusieurs clients. Toutes les entrées et sorties sont
//! « chevauchées » (overlapped) : chaque client a un fil qui lit ses demandes et lui écrit ses
//! réponses et événements sans que l'un bloque l'autre.
//!
//! Sécurité :
//! - droits du tube : système (tout), administrateurs et utilisateur de la console (lire, écrire,
//!   **sans** créer d'instance du tube : `FILE_APPEND_DATA` retiré) ; mis à jour à chaque
//!   changement de session (`SetSecurityInfo`, qui vaut pour tout le tube) ;
//! - le service garde toujours une instance ouverte (la suivante est créée avant de passer la
//!   précédente à son client), et crée la première avec `FILE_FLAG_FIRST_PIPE_INSTANCE` : un
//!   programme qui aurait pris le nom avant lui est détecté ;
//! - connexions par le réseau refusées (`PIPE_REJECT_REMOTE_CLIENTS`) ; chaque client doit être
//!   dans la session de la console (`GetNamedPipeClientSessionId`) ;
//! - le client vérifie que le serveur est en session 0 (un service) : un programme ordinaire qui
//!   prendrait le nom ne pourrait pas lui envoyer un faux lien de connexion.
//!
//! Le contenu des messages (lien de connexion, compte) n'est jamais écrit dans un journal.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use accio_pc_protocole::{Accord, Offre, canal as messages};
use serde_json::{Value, json};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    SE_KERNEL_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_NONE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
    GetNamedPipeServerSessionId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, SetNamedPipeHandleState,
    WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcessToken, ResetEvent,
    SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

/// Nom du canal
pub const NOM: &str = r"\\.\pipe\AccioPC.Interface";
/// Taille maximale d'un message
pub const TAILLE_MAX: usize = accio_pc_protocole::MESSAGE_MAX;
/// Messages en attente d'envoi : au-delà, le client ne lit plus et il est déconnecté
const FILE_MAX: usize = 256;
const CLIENTS_MAX: usize = 16;
const PREMIERE_DEMANDE_MS: u32 = 10_000;
/// Demandes en cours pour un même client
const DEMANDES_MAX: usize = 8;
/// Une écriture qui ne se termine pas en ce délai : client bloqué, déconnecté
const DELAI_ECRITURE: u32 = 5000;

/// Ce que le service fait des clients du canal
pub trait Gestionnaire: Send + Sync + 'static {
    /// Fonctions du socle ; leur disponibilité matérielle reste publiée dans l'état.
    fn offre(&self) -> Offre {
        Offre::socle()
    }
    /// Premier message envoyé à chaque client
    fn bonjour(&self) -> Value;
    /// Traite une demande et rend la réponse (avec son `id`). Appelé sur un fil à part : une
    /// demande longue ne retarde pas les événements des autres.
    fn traiter(&self, demande: &Value, client: &Arc<Sortie>) -> Value;
    /// Client parti
    fn deconnecte(&self, client: &Arc<Sortie>);
    /// Ligne du journal du service (jamais le contenu d'un message)
    fn journal(&self, ligne: &str);
}

/// Handle Windows partagé entre fils (objet noyau, sûr entre fils)
#[derive(Clone, Copy)]
pub struct Objet(pub HANDLE);
// SAFETY: un handle d'objet noyau s'utilise depuis n'importe quel fil.
unsafe impl Send for Objet {}
// SAFETY: idem, aucune donnée Rust derrière le handle.
unsafe impl Sync for Objet {}

/// Handle fermé en fin de portée
pub(crate) struct Possede(pub(crate) HANDLE);
// SAFETY: idem `Objet` ; un seul propriétaire le ferme.
unsafe impl Send for Possede {}
// SAFETY: partagé, il ne sert qu'à des appels du noyau sûrs entre fils (SetEvent, Wait*) ; il
// n'est fermé que par Drop, quand plus personne ne le partage.
unsafe impl Sync for Possede {}

impl Drop for Possede {
    fn drop(&mut self) {
        // SAFETY: handle possédé, fermé une seule fois.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn evenement(manuel: bool) -> Result<Possede, String> {
    // SAFETY: événement anonyme, fermé par `Possede`.
    unsafe { CreateEventW(None, manuel, false, PCWSTR::null()) }
        .map(Possede)
        .map_err(|e| format!("événement : {e}"))
}

fn large(texte: &str) -> Vec<u16> {
    texte.encode_utf16().chain(std::iter::once(0)).collect()
}

fn code(e: &windows::core::Error, attendu: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    e.code() == attendu.to_hresult()
}

// --- Client vu du serveur ---

/// Ce que le serveur envoie à un client : réponses et événements, dans l'ordre
pub struct Sortie {
    file: Mutex<VecDeque<Vec<u8>>>,
    signal: Possede,
    ferme: AtomicBool,
    /// Session Windows du client
    pub session: u32,
    /// Numéro du client (journal)
    pub numero: u64,
    demandes: AtomicUsize,
    contrat: Mutex<messages::Session>,
}

impl Sortie {
    fn nouvelle(session: u32, numero: u64, offre: Offre) -> Result<Arc<Sortie>, String> {
        Ok(Arc::new(Sortie {
            file: Mutex::new(VecDeque::new()),
            signal: evenement(false)?,
            ferme: AtomicBool::new(false),
            session,
            numero,
            demandes: AtomicUsize::new(0),
            contrat: Mutex::new(messages::Session::nouvelle(offre)),
        }))
    }

    /// Met un message en file ; faux si le client est parti ou ne lit plus (il est alors fermé)
    pub fn envoyer(&self, message: &Value) -> bool {
        if self.ferme.load(Ordering::Acquire) {
            return false;
        }
        let mut octets = message.to_string().into_bytes();
        if octets.len() > TAILLE_MAX {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            octets = json!({"id": id, "ok": false, "erreur": "Réponse trop longue."})
                .to_string()
                .into_bytes();
        }
        let Ok(mut file) = self.file.lock() else {
            return false;
        };
        if file.len() >= FILE_MAX {
            drop(file);
            self.fermer();
            return false;
        }
        file.push_back(octets);
        drop(file);
        // SAFETY: événement possédé par la sortie.
        let _ = unsafe { SetEvent(self.signal.0) };
        true
    }

    /// Demande la fermeture de ce client (son fil le déconnecte)
    pub fn fermer(&self) {
        self.ferme.store(true, Ordering::Release);
        // SAFETY: événement possédé par la sortie.
        let _ = unsafe { SetEvent(self.signal.0) };
    }

    pub fn est_ferme(&self) -> bool {
        self.ferme.load(Ordering::Acquire)
    }
}

// --- Serveur ---

/// Réglages du serveur ; `essai` : droits et session du processus courant (essais sans service)
pub struct Reglages {
    pub nom: String,
    pub essai: bool,
}

/// Lance le serveur sur un fil. `arret` (réarmement manuel) l'arrête, avec tous ses clients ;
/// `session` (réarmement automatique) signale un changement de session Windows.
pub fn lancer(
    g: Arc<dyn Gestionnaire>,
    reglages: Reglages,
    arret: Objet,
    session: Objet,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut s = Serveur {
            g,
            reglages,
            arret,
            clients: Vec::new(),
            numero: AtomicU64::new(0),
        };
        s.boucle(session);
        for (sortie, fil) in s.clients.drain(..) {
            sortie.fermer();
            let _ = fil.join();
        }
    })
}

struct Serveur {
    g: Arc<dyn Gestionnaire>,
    reglages: Reglages,
    arret: Objet,
    clients: Vec<(Arc<Sortie>, JoinHandle<()>)>,
    numero: AtomicU64,
}

impl Serveur {
    /// Session des clients admis
    fn session_admise(&self) -> u32 {
        if self.reglages.essai {
            session_du_processus()
        } else {
            // SAFETY: fonction sans paramètre.
            unsafe { WTSGetActiveConsoleSessionId() }
        }
    }

    /// Droits du tube (SDDL), et vrai si un utilisateur est admis. Essai : le serveur tourne
    /// sous le compte de l'utilisateur, qui doit pouvoir créer les instances.
    fn droits(&self) -> (String, bool) {
        if self.reglages.essai {
            let sid = sid_du_processus();
            let mut d = sddl(None);
            if let Some(sid) = &sid {
                d.push_str(&format!("(A;;GA;;;{sid})"));
            }
            (d, sid.is_some())
        } else {
            let sid = sid_console();
            (sddl(sid.as_deref()), sid.is_some())
        }
    }

    /// Attend `pause` ms ; vrai si l'arrêt est demandé
    fn attendre_arret(&self, pause: u32) -> bool {
        // SAFETY: événement d'arrêt valide pendant toute la vie du serveur.
        unsafe { WaitForSingleObject(self.arret.0, pause) == WAIT_OBJECT_0 }
    }

    fn boucle(&mut self, session: Objet) {
        let mut premiere = true;
        let mut pause = 1000u32;
        loop {
            let (droits, utilisateur) = self.droits();
            let ecoute = match creer_instance(&self.reglages.nom, &droits, premiere) {
                Ok(h) => h,
                Err(e) => {
                    self.g
                        .journal(&format!("Canal de l'interface indisponible : {e}"));
                    if self.attendre_arret(pause) {
                        return;
                    }
                    pause = (pause * 2).min(60_000);
                    continue;
                }
            };
            if premiere {
                self.g.journal(&format!(
                    "Canal de l'interface ouvert ({})",
                    if utilisateur {
                        "utilisateur de la console admis"
                    } else {
                        "aucun utilisateur à la console"
                    }
                ));
            }
            premiere = false;
            pause = 1000;
            match self.accepter(ecoute, session) {
                Fin::Arret => return,
                // Instance suivante impossible à créer : nouvel essai (sans « première
                // instance » : des clients en ont encore)
                Fin::Recreer => {
                    if self.attendre_arret(pause) {
                        return;
                    }
                }
            }
        }
    }

    /// Accepte les clients sur `ecoute` (toujours une instance ouverte d'avance)
    fn accepter(&mut self, mut ecoute: Possede, session: Objet) -> Fin {
        let Ok(connecte) = evenement(true) else {
            return Fin::Recreer;
        };
        loop {
            let mut ov = Box::new(OVERLAPPED {
                hEvent: connecte.0,
                ..Default::default()
            });
            // SAFETY: événement valide.
            let _ = unsafe { ResetEvent(connecte.0) };
            // SAFETY: instance valide ; `ov` vit jusqu'à la fin de l'opération (attendue ou
            // annulée puis attendue ci-dessous).
            let r = unsafe { ConnectNamedPipe(ecoute.0, Some(&mut *ov)) };
            let deja = match r {
                Ok(()) => true,
                Err(e) if code(&e, ERROR_PIPE_CONNECTED) => true,
                Err(e) if code(&e, ERROR_IO_PENDING) => false,
                Err(e) => {
                    self.g
                        .journal(&format!("Canal : attente d'un client : {e}"));
                    return Fin::Recreer;
                }
            };
            if !deja {
                let objets = [self.arret.0, session.0, connecte.0];
                // SAFETY: trois handles valides.
                let signal = unsafe { WaitForMultipleObjects(&objets, false, INFINITE) };
                match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
                    2 => {}
                    1 => {
                        annuler(&ecoute, &ov);
                        self.changer_de_session(&ecoute);
                        continue;
                    }
                    _ => {
                        annuler(&ecoute, &ov);
                        return Fin::Arret;
                    }
                }
                let mut n = 0u32;
                // SAFETY: opération terminée (événement signalé).
                if let Err(e) = unsafe { GetOverlappedResult(ecoute.0, &*ov, &mut n, false) } {
                    self.g
                        .journal(&format!("Canal : connexion d'un client : {e}"));
                    // SAFETY: instance valide.
                    let _ = unsafe { DisconnectNamedPipe(ecoute.0) };
                    continue;
                }
            }
            // Instance suivante d'abord : le nom n'est jamais libre
            let suivante = creer_instance(&self.reglages.nom, &self.droits().0, false);
            let client = std::mem::replace(&mut ecoute, Possede(HANDLE::default()));
            self.admettre(client);
            match suivante {
                Ok(h) => ecoute = h,
                Err(e) => {
                    self.g
                        .journal(&format!("Canal : instance suivante impossible : {e}"));
                    return Fin::Recreer;
                }
            }
        }
    }

    /// Vérifie la session du client, puis lance son fil
    fn admettre(&mut self, tube: Possede) {
        // Une connexion terminée pendant l’attente de ConnectNamedPipe libère sa place.
        self.clients.retain(|(_, fil)| !fil.is_finished());
        if self.clients.len() >= CLIENTS_MAX {
            return;
        }
        let mut session_client = u32::MAX;
        // SAFETY: instance connectée ; sortie dans une variable locale.
        let lue = unsafe { GetNamedPipeClientSessionId(tube.0, &mut session_client) };
        let admise = self.session_admise();
        if lue.is_err() || session_client != admise {
            self.g.journal(&format!(
                "Canal : client refusé (session {}, attendue {admise})",
                if lue.is_ok() {
                    session_client.to_string()
                } else {
                    "illisible".into()
                }
            ));
            // SAFETY: instance connectée, fermée par `Possede`.
            let _ = unsafe { DisconnectNamedPipe(tube.0) };
            return;
        }
        let numero = self.numero.fetch_add(1, Ordering::Relaxed) + 1;
        let sortie = match Sortie::nouvelle(session_client, numero, self.g.offre()) {
            Ok(s) => s,
            Err(e) => {
                self.g.journal(&format!("Canal : {e}"));
                return;
            }
        };
        let g = Arc::clone(&self.g);
        let s = Arc::clone(&sortie);
        let arret = self.arret;
        let fil = std::thread::spawn(move || servir(tube, s, g, arret));
        self.clients.push((sortie, fil));
    }

    /// Nouvel utilisateur à la console : droits du tube mis à jour, clients d'une autre session
    /// déconnectés
    fn changer_de_session(&mut self, ecoute: &Possede) {
        let (droits, utilisateur) = self.droits();
        if let Err(e) = appliquer_droits(ecoute.0, &droits) {
            self.g
                .journal(&format!("Canal : droits non mis à jour : {e}"));
        }
        let admise = self.session_admise();
        let mut partis = 0;
        for (sortie, _) in &self.clients {
            if sortie.session != admise && !sortie.est_ferme() {
                sortie.fermer();
                partis += 1;
            }
        }
        self.g.journal(&format!(
            "Canal : changement de session ({}, {partis} client(s) d'une autre session déconnecté(s))",
            if utilisateur {
                "utilisateur de la console admis"
            } else {
                "aucun utilisateur à la console"
            }
        ));
    }
}

enum Fin {
    Arret,
    Recreer,
}

/// Annule une opération en cours et attend sa fin (la structure `ov` doit vivre jusque-là)
fn annuler(tube: &Possede, ov: &OVERLAPPED) {
    let mut n = 0u32;
    // SAFETY: instance valide ; on attend la fin de l'opération annulée avant de libérer `ov`.
    unsafe {
        let _ = CancelIoEx(tube.0, Some(ov));
        let _ = GetOverlappedResult(tube.0, ov, &mut n, true);
    }
}

/// Droits du tube : système (tout), administrateurs et utilisateur (lire, écrire, sans créer
/// d'instance)
pub fn sddl(utilisateur: Option<&str>) -> String {
    let mut s = String::from("D:P(A;;GA;;;SY)(A;;0x12019b;;;BA)");
    if let Some(sid) = utilisateur {
        s.push_str(&format!("(A;;0x12019b;;;{sid})"));
    }
    s
}

/// Descripteur de sécurité lu d'un texte SDDL, libéré en fin de portée
pub(crate) struct Descripteur(pub(crate) PSECURITY_DESCRIPTOR);

impl Descripteur {
    pub(crate) fn depuis(sddl: &str) -> Result<Self, String> {
        let texte = large(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: texte terminé par un zéro ; descripteur libéré par Drop.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(texte.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|e| format!("droits du canal : {e}"))?;
        Ok(Self(sd))
    }
}

impl Drop for Descripteur {
    fn drop(&mut self) {
        // SAFETY: alloué par ConvertString…, libéré une seule fois.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

fn creer_instance(nom: &str, droits: &str, premiere: bool) -> Result<Possede, String> {
    let d = Descripteur::depuis(droits)?;
    let attributs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: d.0.0,
        bInheritHandle: false.into(),
    };
    // WRITE_DAC : droits changés par ce handle à chaque changement de session
    let mut ouverture =
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAGS_AND_ATTRIBUTES(0x0004_0000);
    if premiere {
        ouverture |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let nom = large(nom);
    // SAFETY: nom terminé par un zéro ; attributs valides pendant l'appel.
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(nom.as_ptr()),
            ouverture,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            TAILLE_MAX as u32,
            TAILLE_MAX as u32,
            0,
            Some(&attributs),
        )
    };
    if h.is_invalid() {
        let e = windows::core::Error::from_thread();
        return Err(if premiere {
            format!("le nom du canal est déjà pris par un autre programme ({e})")
        } else {
            e.to_string()
        });
    }
    Ok(Possede(h))
}

/// Droits d'un tube existant (valent pour toutes ses instances)
fn appliquer_droits(tube: HANDLE, droits: &str) -> Result<(), String> {
    let d = Descripteur::depuis(droits)?;
    let mut present = windows::core::BOOL(0);
    let mut defaut = windows::core::BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: descripteur valide ; la liste reste dans le descripteur jusqu'à la fin.
    unsafe { GetSecurityDescriptorDacl(d.0, &mut present, &mut dacl, &mut defaut) }
        .map_err(|e| e.to_string())?;
    // SAFETY: handle valide ; liste de droits valide pendant l'appel.
    let r = unsafe {
        SetSecurityInfo(
            tube,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if r.is_err() {
        return Err(windows::core::Error::from_hresult(r.to_hresult()).to_string());
    }
    Ok(())
}

pub(crate) fn session_du_processus() -> u32 {
    let mut s = u32::MAX;
    // SAFETY: sortie dans une variable locale.
    let _ = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut s) };
    s
}

/// SID (texte) de l'utilisateur d'un jeton
pub(crate) fn sid_du_jeton(jeton: HANDLE) -> Option<String> {
    let mut taille = 0u32;
    // SAFETY: premier appel pour connaître la taille (il échoue exprès).
    let _ = unsafe { GetTokenInformation(jeton, TokenUser, None, 0, &mut taille) };
    let mut tampon = vec![0u64; (taille as usize).div_ceil(8)];
    // SAFETY: tampon aligné de la taille demandée.
    unsafe {
        GetTokenInformation(
            jeton,
            TokenUser,
            Some(tampon.as_mut_ptr().cast()),
            taille,
            &mut taille,
        )
    }
    .ok()?;
    // SAFETY: le tampon contient une structure TOKEN_USER (et le SID qu'elle désigne).
    let utilisateur = unsafe { &*tampon.as_ptr().cast::<TOKEN_USER>() };
    let mut texte = PWSTR::null();
    // SAFETY: SID valide dans le tampon ; texte alloué par Windows, libéré ci-dessous.
    unsafe { ConvertSidToStringSidW(utilisateur.User.Sid, &mut texte) }.ok()?;
    // SAFETY: chaîne terminée par un zéro rendue par Windows.
    let sid = unsafe { texte.to_string() }.ok();
    // SAFETY: alloué par ConvertSidToStringSidW.
    unsafe { LocalFree(Some(HLOCAL(texte.0.cast()))) };
    sid
}

/// SID de l'utilisateur ouvert à la console (droit du service, compte système) ; aucun si
/// personne n'est connecté
pub fn sid_console() -> Option<String> {
    // SAFETY: fonction sans paramètre.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut jeton = HANDLE::default();
    // SAFETY: sortie dans une variable locale, fermée ci-dessous.
    unsafe { WTSQueryUserToken(session, &mut jeton) }.ok()?;
    let sid = sid_du_jeton(jeton);
    // SAFETY: jeton ouvert ci-dessus.
    let _ = unsafe { CloseHandle(jeton) };
    sid
}

/// Nom du compte ouvert à la console (pour le masquer dans les rapports)
pub fn nom_console() -> Option<String> {
    use windows::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
    };
    // SAFETY: fonction sans paramètre.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut texte = PWSTR::null();
    let mut taille = 0u32;
    // SAFETY: serveur local ; texte alloué par Windows, libéré ci-dessous.
    unsafe { WTSQuerySessionInformationW(None, session, WTSUserName, &mut texte, &mut taille) }
        .ok()?;
    // SAFETY: chaîne terminée par un zéro rendue par Windows.
    let nom = unsafe { texte.to_string() }.ok();
    // SAFETY: alloué par WTSQuerySessionInformationW.
    unsafe { WTSFreeMemory(texte.0.cast()) };
    nom.filter(|n| !n.is_empty())
}

pub(crate) fn sid_du_processus() -> Option<String> {
    let mut jeton = HANDLE::default();
    // SAFETY: pseudo-handle du processus ; jeton fermé ci-dessous.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut jeton) }.ok()?;
    let sid = sid_du_jeton(jeton);
    // SAFETY: jeton ouvert ci-dessus.
    let _ = unsafe { CloseHandle(jeton) };
    sid
}

pub(crate) fn nom_compte() -> Result<String, String> {
    let sid = sid_du_processus().ok_or("Identité du compte introuvable.")?;
    Ok(format!("{NOM}.{}.{}", session_du_processus(), sid))
}

/// Fil d'un client : lit ses demandes, lui écrit réponses et événements, jusqu'à son départ,
/// sa fermeture ou l'arrêt du service
fn servir(tube: Possede, sortie: Arc<Sortie>, g: Arc<dyn Gestionnaire>, arret: Objet) {
    if let Err(e) = echanger(&tube, &sortie, &g, arret) {
        g.journal(&format!("Canal : client {} : {e}", sortie.numero));
    }
    sortie.fermer();
    // SAFETY: instance connectée, fermée ensuite par `Possede`.
    let _ = unsafe { DisconnectNamedPipe(tube.0) };
    g.deconnecte(&sortie);
}

fn echanger(
    tube: &Possede,
    sortie: &Arc<Sortie>,
    g: &Arc<dyn Gestionnaire>,
    arret: Objet,
) -> Result<(), String> {
    let lu = evenement(true)?;
    let ecrit = evenement(true)?;
    let mut tampon = vec![0u8; TAILLE_MAX];
    let mut ov_lecture = Box::new(OVERLAPPED {
        hEvent: lu.0,
        ..Default::default()
    });
    let offre = g.offre();
    let mut bonjour = g.bonjour();
    bonjour["protocole"] = json!(offre.protocole);
    bonjour["protocole_min"] = json!(offre.protocole_min);
    bonjour["capacites"] = json!(offre.capacites);
    bonjour["negociation"] = json!(true);
    sortie.envoyer(&bonjour);
    let debut = std::time::Instant::now();
    let mut premiere_demande = true;
    let mut lecture_en_cours = false;
    let resultat = loop {
        if !lecture_en_cours {
            // SAFETY: événement valide.
            let _ = unsafe { ResetEvent(lu.0) };
            *ov_lecture = OVERLAPPED {
                hEvent: lu.0,
                ..Default::default()
            };
            // SAFETY: tampon et `ov_lecture` vivent jusqu'à la fin de l'opération (attendue
            // ou annulée puis attendue en sortie de boucle).
            match unsafe { ReadFile(tube.0, Some(&mut tampon), None, Some(&mut *ov_lecture)) } {
                Ok(()) => {}
                Err(e) if code(&e, ERROR_IO_PENDING) || code(&e, ERROR_MORE_DATA) => {}
                Err(e) if code(&e, ERROR_BROKEN_PIPE) => break Ok(()),
                Err(e) => break Err(format!("lecture : {e}")),
            }
            lecture_en_cours = true;
        }
        let objets = [lu.0, sortie.signal.0, arret.0];
        let delai = if premiere_demande {
            PREMIERE_DEMANDE_MS
                .saturating_sub(u32::try_from(debut.elapsed().as_millis()).unwrap_or(u32::MAX))
        } else {
            INFINITE
        };
        // SAFETY: trois handles valides.
        let signal = unsafe { WaitForMultipleObjects(&objets, false, delai) };
        match signal.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => {
                lecture_en_cours = false;
                let mut n = 0u32;
                // SAFETY: opération terminée (événement signalé).
                match unsafe { GetOverlappedResult(tube.0, &*ov_lecture, &mut n, false) } {
                    Ok(()) => {
                        premiere_demande = false;
                        recevoir(&tampon[..n as usize], sortie, g);
                    }
                    Err(e) if code(&e, ERROR_MORE_DATA) => {
                        break Err("message de plus de 64 Kio : déconnecté".into());
                    }
                    Err(e) if code(&e, ERROR_BROKEN_PIPE) => break Ok(()),
                    Err(e) => break Err(format!("lecture : {e}")),
                }
            }
            1 => {
                if sortie.est_ferme() {
                    break Ok(());
                }
                if let Err(e) = vider(tube, sortie, &ecrit) {
                    break Err(e);
                }
            }
            _ => break Ok(()),
        }
    };
    if lecture_en_cours {
        annuler(tube, &ov_lecture);
    }
    resultat
}

/// Écrit les messages en file, un par un
fn vider(tube: &Possede, sortie: &Sortie, ecrit: &Possede) -> Result<(), String> {
    loop {
        let message = match sortie.file.lock() {
            Ok(mut f) => f.pop_front(),
            Err(_) => return Err("file des messages inutilisable".into()),
        };
        let Some(message) = message else {
            return Ok(());
        };
        // SAFETY: événement valide.
        let _ = unsafe { ResetEvent(ecrit.0) };
        let mut ov = Box::new(OVERLAPPED {
            hEvent: ecrit.0,
            ..Default::default()
        });
        // SAFETY: message et `ov` vivent jusqu'à la fin de l'opération (attendue ci-dessous).
        match unsafe { WriteFile(tube.0, Some(&message), None, Some(&mut *ov)) } {
            Ok(()) => {}
            Err(e) if code(&e, ERROR_IO_PENDING) => {}
            Err(e) if code(&e, ERROR_BROKEN_PIPE) => return Err("client parti".into()),
            Err(e) => return Err(format!("écriture : {e}")),
        }
        // SAFETY: événement valide.
        if unsafe { WaitForSingleObject(ecrit.0, DELAI_ECRITURE) } == WAIT_TIMEOUT {
            annuler(tube, &ov);
            return Err("le client ne lit plus : déconnecté".into());
        }
        let mut n = 0u32;
        // SAFETY: opération terminée.
        unsafe { GetOverlappedResult(tube.0, &*ov, &mut n, false) }
            .map_err(|e| format!("écriture : {e}"))?;
    }
}

/// Une demande reçue : traitée sur un fil à part
fn recevoir(octets: &[u8], sortie: &Arc<Sortie>, g: &Arc<dyn Gestionnaire>) {
    let demande: Value = match serde_json::from_slice(octets) {
        Ok(v @ Value::Object(_)) => v,
        _ => {
            sortie.envoyer(&json!({"id": null, "ok": false, "erreur": "Demande illisible."}));
            return;
        }
    };
    let reponse = match sortie.contrat.lock() {
        Ok(mut contrat) => contrat.recevoir(&demande),
        Err(_) => Some(messages::refus(&demande["id"], "indisponible")),
    };
    if let Some(reponse) = reponse {
        sortie.envoyer(&reponse);
        return;
    }
    if sortie.demandes.fetch_add(1, Ordering::AcqRel) >= DEMANDES_MAX {
        sortie.demandes.fetch_sub(1, Ordering::AcqRel);
        let id = demande.get("id").cloned().unwrap_or(Value::Null);
        sortie.envoyer(&json!({"id": id, "ok": false, "erreur": "Trop de demandes en cours."}));
        return;
    }
    let g = Arc::clone(g);
    let s = Arc::clone(sortie);
    std::thread::spawn(move || {
        let reponse = g.traiter(&demande, &s);
        s.envoyer(&reponse);
        s.demandes.fetch_sub(1, Ordering::AcqRel);
    });
}

// --- Client (interface, essais) ---

/// Client du canal. `envoyer` et `recevoir` peuvent s'appeler depuis deux fils.
pub struct Client {
    tube: Possede,
    lecture: Mutex<(Possede, Vec<u8>)>,
    ecriture: Mutex<Possede>,
}

impl Client {
    /// À appeler juste après le bonjour, avant toute commande. Un ancien socle sans
    /// `negociation` garde son contrat v1 : aucune commande inconnue ne lui est envoyée.
    pub fn negocier(
        &self,
        bonjour: &Value,
        offre: &Offre,
        delai: Duration,
    ) -> Result<Accord, String> {
        let socle = Offre::lire(bonjour).map_err(|_| "Annonce du canal illisible.")?;
        let attendu = socle
            .negocier(offre)
            .map_err(|e| format!("Versions du canal incompatibles : {e:?}."))?;
        if bonjour.get("negociation").and_then(Value::as_bool) != Some(true) {
            return Ok(attendu);
        }
        self.envoyer(&json!({"id": "negociation", "demande": "bonjour", "parametres": offre}))?;
        let reponse = self
            .recevoir(delai)?
            .ok_or("Négociation du canal sans réponse.")?;
        if reponse["id"] != "negociation" || reponse["ok"] != true {
            return Err("Négociation du canal refusée.".into());
        }
        let accord: Accord = serde_json::from_value(reponse["donnees"].clone())
            .map_err(|_| "Accord du canal illisible.")?;
        if accord != attendu {
            return Err("Accord du canal différent des capacités annoncées.".into());
        }
        Ok(accord)
    }
    /// Se connecte au service (attend une instance libre au plus `delai`), vérifie qu'il est en
    /// session 0, comme un service
    pub fn connecter(delai: Duration) -> Result<Client, String> {
        Client::connecter_a(NOM, delai, true)
    }

    pub fn connecter_compte(delai: Duration) -> Result<Client, String> {
        let client = Self::connecter_a(&nom_compte()?, delai, false)?;
        let mut session = u32::MAX;
        let mut pid = 0;
        // SÛRETÉ : le tube est ouvert jusqu’à la fin des deux contrôles.
        unsafe {
            GetNamedPipeServerSessionId(client.tube.0, &mut session).and_then(|_| {
                windows::Win32::System::Pipes::GetNamedPipeServerProcessId(client.tube.0, &mut pid)
            })
        }
        .map_err(|e| format!("Identité du serveur du compte : {e}"))?;
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SÛRETÉ : droits de consultation seuls, handles possédés par les gardes.
        let processus = Possede(
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
                .map_err(|e| e.to_string())?,
        );
        let mut jeton = HANDLE::default();
        unsafe { OpenProcessToken(processus.0, TOKEN_QUERY, &mut jeton) }
            .map_err(|e| e.to_string())?;
        let jeton = Possede(jeton);
        let sid = sid_du_processus().ok_or("Compte du client inconnu.")?;
        if session != session_du_processus() || sid_du_jeton(jeton.0).as_ref() != Some(&sid) {
            return Err("Le canal appartient à un autre compte ou à une autre session.".into());
        }
        Ok(client)
    }

    fn connecter_a(nom: &str, delai: Duration, exiger_service: bool) -> Result<Client, String> {
        let nom_w = large(nom);
        let fin = std::time::Instant::now() + delai;
        let tube = loop {
            // SAFETY: nom terminé par un zéro ; handle fermé par `Possede`.
            let r = unsafe {
                CreateFileW(
                    PCWSTR(nom_w.as_ptr()),
                    GENERIC_READ.0 | FILE_WRITE_DATA.0 | FILE_WRITE_ATTRIBUTES.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            match r {
                Ok(h) => break Possede(h),
                Err(e) if code(&e, ERROR_PIPE_BUSY) && std::time::Instant::now() < fin => {
                    // SAFETY: nom terminé par un zéro.
                    let _ = unsafe { WaitNamedPipeW(PCWSTR(nom_w.as_ptr()), 500) };
                }
                // Service en train de (re)démarrer : le canal n'existe pas encore
                Err(e)
                    if code(&e, windows::Win32::Foundation::ERROR_FILE_NOT_FOUND)
                        && std::time::Instant::now() < fin =>
                {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => return Err(format!("canal du service : {e}")),
            }
        };
        if exiger_service {
            let mut session = u32::MAX;
            // SAFETY: tube ouvert ; sortie dans une variable locale.
            unsafe { GetNamedPipeServerSessionId(tube.0, &mut session) }
                .map_err(|e| format!("canal du service : {e}"))?;
            if session != 0 {
                return Err(format!(
                    "le canal est tenu par un programme de la session {session}, pas par le service : refusé"
                ));
            }
        }
        let mode = PIPE_READMODE_MESSAGE;
        // SAFETY: tube ouvert, mode local.
        unsafe { SetNamedPipeHandleState(tube.0, Some(&mode), None, None) }
            .map_err(|e| format!("mode message : {e}"))?;
        Ok(Client {
            tube,
            lecture: Mutex::new((evenement(true)?, vec![0u8; TAILLE_MAX])),
            ecriture: Mutex::new(evenement(true)?),
        })
    }

    pub fn envoyer(&self, message: &Value) -> Result<(), String> {
        let octets = message.to_string().into_bytes();
        if octets.len() > TAILLE_MAX {
            return Err("message de plus de 64 Kio".into());
        }
        let ecrit = self.ecriture.lock().map_err(|_| "canal inutilisable")?;
        // SAFETY: événement valide.
        let _ = unsafe { ResetEvent(ecrit.0) };
        let mut ov = Box::new(OVERLAPPED {
            hEvent: ecrit.0,
            ..Default::default()
        });
        // SAFETY: message et `ov` vivent jusqu'à la fin de l'opération, attendue ci-dessous.
        match unsafe { WriteFile(self.tube.0, Some(&octets), None, Some(&mut *ov)) } {
            Ok(()) => {}
            Err(e) if code(&e, ERROR_IO_PENDING) => {}
            Err(e) => return Err(format!("envoi : {e}")),
        }
        let mut n = 0u32;
        // SAFETY: on attend la fin de l'opération.
        unsafe { GetOverlappedResult(self.tube.0, &*ov, &mut n, true) }
            .map_err(|e| format!("envoi : {e}"))
    }

    /// Prochain message, ou `None` après `delai`
    pub fn recevoir(&self, delai: Duration) -> Result<Option<Value>, String> {
        let mut garde = self.lecture.lock().map_err(|_| "canal inutilisable")?;
        let (lu, tampon) = &mut *garde;
        // SAFETY: événement valide.
        let _ = unsafe { ResetEvent(lu.0) };
        let mut ov = Box::new(OVERLAPPED {
            hEvent: lu.0,
            ..Default::default()
        });
        // SAFETY: tampon et `ov` vivent jusqu'à la fin de l'opération (attendue, ou annulée
        // puis attendue).
        match unsafe { ReadFile(self.tube.0, Some(tampon), None, Some(&mut *ov)) } {
            Ok(()) => {}
            Err(e) if code(&e, ERROR_IO_PENDING) => {}
            Err(e) if code(&e, ERROR_BROKEN_PIPE) => {
                return Err("le service a fermé le canal".into());
            }
            Err(e) => return Err(format!("réception : {e}")),
        }
        let ms = u32::try_from(delai.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: événement valide.
        if unsafe { WaitForSingleObject(lu.0, ms) } == WAIT_TIMEOUT {
            // SAFETY: tube valide ; l'opération annulée est attendue juste après.
            let _ = unsafe { CancelIoEx(self.tube.0, Some(&*ov)) };
        }
        let mut n = 0u32;
        // SAFETY: on attend la fin de l'opération (terminée ou annulée).
        match unsafe { GetOverlappedResult(self.tube.0, &*ov, &mut n, true) } {
            Ok(()) => serde_json::from_slice(&tampon[..n as usize])
                .map(Some)
                .map_err(|e| format!("message illisible : {e}")),
            Err(e) if code(&e, windows::Win32::Foundation::ERROR_OPERATION_ABORTED) => Ok(None),
            Err(e) if code(&e, ERROR_BROKEN_PIPE) => Err("le service a fermé le canal".into()),
            Err(e) => Err(format!("réception : {e}")),
        }
    }
}

/// Sortie sans client, pour les essais du cœur
#[cfg(test)]
pub fn tests_sortie() -> Arc<Sortie> {
    Sortie::nouvelle(0, 0, Offre::socle()).expect("sortie d'essai")
}

/// Messages en file d'une sortie d'essai
#[cfg(test)]
pub fn tests_messages(s: &Sortie) -> Vec<Value> {
    s.file
        .lock()
        .expect("file")
        .drain(..)
        .filter_map(|o| serde_json::from_slice(&o).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use accio_pc_protocole::PROTOCOLE;
    use std::time::Instant;

    struct Echo {
        lignes: Mutex<Vec<String>>,
        partis: AtomicUsize,
        abonnes: Mutex<Vec<Arc<Sortie>>>,
    }

    impl Gestionnaire for Echo {
        fn bonjour(&self) -> Value {
            json!({"evenement": "bonjour", "protocole": PROTOCOLE})
        }
        fn traiter(&self, demande: &Value, client: &Arc<Sortie>) -> Value {
            let id = demande["id"].clone();
            match demande["demande"].as_str() {
                Some("abonner") => {
                    self.abonnes
                        .lock()
                        .expect("abonnés")
                        .push(Arc::clone(client));
                    json!({"id": id, "ok": true, "donnees": {}})
                }
                Some("diffuser") => {
                    for s in self.abonnes.lock().expect("abonnés").iter() {
                        s.envoyer(&json!({"evenement": "etat", "n": demande["n"]}));
                    }
                    json!({"id": id, "ok": true, "donnees": {}})
                }
                Some("lent") => {
                    std::thread::sleep(Duration::from_millis(800));
                    json!({"id": id, "ok": true, "donnees": {}})
                }
                Some("grand") => json!({"id": id, "ok": true, "donnees": "x".repeat(70_000)}),
                _ => json!({"id": id, "ok": false, "erreur": "Demande inconnue."}),
            }
        }
        fn deconnecte(&self, _client: &Arc<Sortie>) {
            self.partis.fetch_add(1, Ordering::AcqRel);
        }
        fn journal(&self, ligne: &str) {
            self.lignes.lock().expect("journal").push(ligne.to_owned());
        }
    }

    fn serveur(nom: &str) -> (Arc<Echo>, Possede, Possede, JoinHandle<()>) {
        let g = Arc::new(Echo {
            lignes: Mutex::new(Vec::new()),
            partis: AtomicUsize::new(0),
            abonnes: Mutex::new(Vec::new()),
        });
        let arret = evenement(true).expect("arrêt");
        let session = evenement(false).expect("session");
        let fil = lancer(
            Arc::clone(&g) as Arc<dyn Gestionnaire>,
            Reglages {
                nom: nom.into(),
                essai: true,
            },
            Objet(arret.0),
            Objet(session.0),
        );
        (g, arret, session, fil)
    }

    fn nom_essai(etiquette: &str) -> String {
        format!(r"\\.\pipe\AccioPC.Essai.{etiquette}.{}", std::process::id())
    }

    fn attendre(client: &Client, cle: &str, valeur: &Value) -> Value {
        let fin = Instant::now() + Duration::from_secs(10);
        while Instant::now() < fin {
            if let Some(m) = client
                .recevoir(Duration::from_millis(500))
                .expect("réception")
                && &m[cle] == valeur
            {
                return m;
            }
        }
        panic!("message {cle} = {valeur} non reçu");
    }

    #[test]
    #[ignore = "Mesure isolée des ressources Windows sur mille connexions"]
    fn endurance_tube() {
        let nom = nom_essai("endurance");
        let (g, arret, _session, fil) = serveur(&nom);
        let relier = || {
            let client =
                Client::connecter_a(&nom, Duration::from_secs(5), false).expect("connexion");
            attendre(&client, "evenement", &json!("bonjour"));
            client
                .envoyer(&json!({"id":1,"demande":"etat"}))
                .expect("demande");
            attendre(&client, "id", &json!(1));
        };
        for _ in 0..32 {
            relier();
        }
        let avant = crate::endurance::mesurer("Tube avant", 0);
        for n in 1..=1000 {
            relier();
            g.lignes.lock().expect("journal de test").clear();
            if n == 500 {
                crate::endurance::mesurer("Tube 500", 0);
            }
        }
        let fin = Instant::now() + Duration::from_secs(5);
        while g.partis.load(Ordering::Acquire) < 1032 && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(g.partis.load(Ordering::Acquire), 1032);
        let apres = crate::endurance::mesurer("Tube 1000", 0);
        // SÛRETÉ : le garde arret reste vivant jusqu’à la fin du serveur.
        unsafe { SetEvent(arret.0) }.expect("arrêt");
        fil.join().expect("fin du serveur");
        crate::endurance::verifier(&avant, &apres);
    }

    #[test]
    fn capacite_du_tube_et_place_liberee() {
        let nom = nom_essai("plafond");
        let (g, arret, _session, fil) = serveur(&nom);
        let mut clients = Vec::new();
        for _ in 0..CLIENTS_MAX {
            let client =
                Client::connecter_a(&nom, Duration::from_secs(3), false).expect("connexion");
            attendre(&client, "evenement", &json!("bonjour"));
            clients.push(client);
        }
        let refuse = Client::connecter_a(&nom, Duration::from_secs(3), false);
        if let Ok(client) = refuse {
            assert!(client.recevoir(Duration::from_secs(2)).is_err());
        }
        clients.pop();
        let fin = Instant::now() + Duration::from_secs(3);
        while g.partis.load(Ordering::Acquire) == 0 && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(10));
        }
        let client =
            Client::connecter_a(&nom, Duration::from_secs(3), false).expect("place libérée");
        attendre(&client, "evenement", &json!("bonjour"));
        drop(clients);
        drop(client);
        // SÛRETÉ : événement du serveur, joint avant la libération de son garde.
        unsafe { SetEvent(arret.0) }.expect("arrêt");
        fil.join().expect("fin du serveur");
    }

    #[test]
    fn versions_et_capacites_sur_le_tube() {
        let nom = nom_essai("versions");
        let (_g, arret, _session, fil) = serveur(&nom);
        let client = Client::connecter_a(&nom, Duration::from_secs(5), false).expect("client");
        let bonjour = attendre(&client, "evenement", &json!("bonjour"));
        client
            .envoyer(&json!({"id": 1, "demande": "bonjour", "parametres": {
                "protocole": 7, "protocole_min": 1, "capacites": ["etat", "future"]
            }}))
            .expect("négociation");
        let accord = attendre(&client, "id", &json!(1));
        client
            .envoyer(&json!({"id": 2, "demande": "acces.connexion"}))
            .expect("capacité absente");
        let refuse = attendre(&client, "id", &json!(2));
        client
            .envoyer(&json!({"id": 3, "demande": "inconnue"}))
            .expect("inconnue");
        let inconnu = attendre(&client, "id", &json!(3));
        drop(client);
        // SÛRETÉ : événement possédé, serveur rejoint avant sa fermeture.
        unsafe { SetEvent(arret.0) }.expect("arrêt");
        fil.join().expect("serveur");
        assert_eq!(bonjour["negociation"], true);
        assert_eq!(
            accord["donnees"],
            json!({"protocole": 1, "capacites": ["etat"]})
        );
        assert_eq!(refuse["code"], "capacite_absente");
        assert_eq!(inconnu["erreur"], "Demande inconnue.");
    }

    #[test]
    fn plusieurs_clients_reponses_et_evenements() {
        let nom = nom_essai("clients");
        let (g, arret, _session, fil) = serveur(&nom);
        let a = Client::connecter_a(&nom, Duration::from_secs(5), false).expect("client a");
        let b = Client::connecter_a(&nom, Duration::from_secs(5), false).expect("client b");
        for c in [&a, &b] {
            let m = attendre(c, "evenement", &json!("bonjour"));
            assert_eq!(m["protocole"], json!(PROTOCOLE));
        }
        a.envoyer(&json!({"id": 1, "demande": "abonner"}))
            .expect("abonner");
        assert_eq!(attendre(&a, "id", &json!(1))["ok"], json!(true));
        b.envoyer(&json!({"id": 2, "demande": "diffuser", "n": 5}))
            .expect("diffuser");
        assert_eq!(attendre(&b, "id", &json!(2))["ok"], json!(true));
        assert_eq!(attendre(&a, "evenement", &json!("etat"))["n"], json!(5));

        // Une demande lente ne retarde pas la suivante
        let debut = Instant::now();
        a.envoyer(&json!({"id": 3, "demande": "lent"}))
            .expect("lent");
        a.envoyer(&json!({"id": 4, "demande": "inconnue"}))
            .expect("inconnue");
        let m = attendre(&a, "id", &json!(4));
        assert_eq!(m["erreur"], json!("Demande inconnue."));
        assert!(debut.elapsed() < Duration::from_millis(700));
        attendre(&a, "id", &json!(3));

        // Réponse trop longue : remplacée par une erreur
        b.envoyer(&json!({"id": 5, "demande": "grand"}))
            .expect("grand");
        assert_eq!(
            attendre(&b, "id", &json!(5))["erreur"],
            json!("Réponse trop longue.")
        );

        // Message illisible : erreur sans id
        b.envoyer(&json!("pas un objet")).expect("illisible");
        assert_eq!(
            attendre(&b, "erreur", &json!("Demande illisible."))["id"],
            Value::Null
        );

        drop(b);
        let fin = Instant::now() + Duration::from_secs(5);
        while g.partis.load(Ordering::Acquire) < 1 && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(g.partis.load(Ordering::Acquire), 1);

        // SAFETY: événement d'arrêt du serveur d'essai.
        unsafe { SetEvent(arret.0) }.expect("arrêt");
        fil.join().expect("fin du serveur");
        assert!(
            a.recevoir(Duration::from_secs(2)).is_err(),
            "client encore servi"
        );
        let lignes = g.lignes.lock().expect("journal").clone();
        assert!(
            lignes
                .iter()
                .any(|l| l.contains("Canal de l'interface ouvert"))
        );
    }

    #[test]
    fn nom_deja_pris_detecte() {
        let nom = nom_essai("pris");
        // Un autre programme a pris le nom avant le service
        let squatteur = creer_instance(&nom, &sddl(None), true).expect("squat");
        assert!(creer_instance(&nom, &sddl(None), true).is_err());
        drop(squatteur);
        assert!(creer_instance(&nom, &sddl(None), true).is_ok());
    }

    #[test]
    fn client_refuse_un_serveur_hors_session_0() {
        // Essais lancés par un service (compilation GitHub) : déjà en session 0
        if session_du_processus() == 0 {
            return;
        }
        let nom = nom_essai("session");
        let (_g, arret, _session, fil) = serveur(&nom);
        let e = Client::connecter_a(&nom, Duration::from_secs(5), true)
            .err()
            .expect("serveur d'une session ordinaire accepté");
        assert!(e.contains("pas par le service"), "{e}");
        // SAFETY: événement d'arrêt du serveur d'essai.
        unsafe { SetEvent(arret.0) }.expect("arrêt");
        fil.join().expect("fin du serveur");
    }

    /// Droits de l'utilisateur : il ne peut pas créer d'instance du tube. Et les droits changés
    /// sur une instance valent pour tout le tube : retirer l'utilisateur empêche ses nouvelles
    /// connexions.
    #[test]
    fn droits_de_l_utilisateur_et_mise_a_jour() {
        // Lancé élevé (administrateurs admis), l'essai ne prouverait rien
        let eleve = std::process::Command::new("net")
            .arg("session")
            .output()
            .is_ok_and(|s| s.status.success());
        if eleve {
            return;
        }
        let sid = sid_du_processus().expect("SID");
        let nom = nom_essai("droits-utilisateur");
        let _premiere = creer_instance(&nom, &sddl(Some(&sid)), true).expect("instance");
        let refus = creer_instance(&nom, &sddl(Some(&sid)), false)
            .err()
            .expect("instance créée par l'utilisateur");
        assert!(refus.contains("0x80070005"), "{refus}");

        let nom = nom_essai("droits-mise-a-jour");
        let tout = format!("{}(A;;GA;;;{sid})", sddl(None));
        // Trois instances libres : un refus ne peut pas venir d'un tube occupé
        let instances: Vec<Possede> = (0..3)
            .map(|i| creer_instance(&nom, &tout, i == 0).expect("instance"))
            .collect();
        let ouvrir = || {
            let n = large(&nom);
            // SAFETY: nom terminé par un zéro ; handle fermé tout de suite.
            unsafe {
                CreateFileW(
                    PCWSTR(n.as_ptr()),
                    GENERIC_READ.0 | FILE_WRITE_DATA.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            }
            .map(|h| drop(Possede(h)))
        };
        assert!(ouvrir().is_ok(), "utilisateur admis refusé");
        appliquer_droits(instances[1].0, &sddl(None)).expect("droits");
        let refus = ouvrir().expect_err("utilisateur retiré encore admis");
        assert!(
            code(&refus, windows::Win32::Foundation::ERROR_ACCESS_DENIED),
            "{refus}"
        );
    }

    #[test]
    fn sddl_sans_creation_d_instance() {
        assert_eq!(sddl(None), "D:P(A;;GA;;;SY)(A;;0x12019b;;;BA)");
        assert!(sddl(Some("S-1-5-21-1-2-3-1001")).ends_with("(A;;0x12019b;;;S-1-5-21-1-2-3-1001)"));
        assert!(Descripteur::depuis(&sddl(Some("S-1-5-21-1-2-3-1001"))).is_ok());
        // 0x12019b : lecture, écriture des données et des attributs, sans FILE_APPEND_DATA (4)
        assert_eq!(0x12019b & 0x4, 0);
    }
}
