//! Presse-papiers de Windows pour le canal à double certificat (`collage`).
//!
//! Le service tourne en session 0 : il n'a pas accès au presse-papiers de la session ouverte.
//! Il lance donc un processus d'aide, `accio-pc presse-papiers`, sous le compte système dans la
//! session de la console (bureau `winsta0\default`, comme le moteur), et lui parle par deux
//! tubes anonymes (entrée et sortie standard) :
//!
//! | Demande | Réponse |
//! |---|---|
//! | `seq` | `seq <n>` : compteur de modifications du presse-papiers |
//! | `lire` | `texte <octets>` puis le texte en UTF-8 (vide si aucun texte) |
//! | `ecrire <octets>` puis le texte en UTF-8 | `ok` |
//!
//! Toute demande peut recevoir `erreur <message>` (sans le texte). L'aide s'arrête à la
//! fermeture de son entrée, et avec le service (objet tâche « tuer à la fermeture »). Le service
//! la relance au besoin : dans la nouvelle session si la session de la console a changé, ou si
//! elle ne répond plus en 5 s.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, GlobalFree, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, SetHandleInformation,
    WAIT_FAILED,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessAsUserW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, SetEvent, TerminateProcess,
    UpdateProcThreadAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, HWND_MESSAGE, MSG, MsgWaitForMultipleObjects,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::{PCWSTR, PWSTR, w};

/// Texte le plus long échangé avec l'aide (UTF-8)
const TEXTE_MAX: usize = 16 * 1024 * 1024;
/// Délai de réponse de l'aide
const DELAI: Duration = Duration::from_secs(5);

// --- Processus d'aide (`accio-pc presse-papiers`) ---

/// Demande lue sur l'entrée standard de l'aide
enum Demande {
    Seq,
    Lire,
    Ecrire(Vec<u8>),
    /// Entrée fermée : fin de l'aide
    Fin,
    Erreur(String),
}

/// Boucle du processus d'aide, jusqu'à la fermeture de l'entrée standard
pub fn servir() -> Result<(), String> {
    // SAFETY: événement anonyme à réinitialisation automatique, fermé par `Handle` quand le
    // dernier des deux fils le lâche.
    let evenement = Arc::new(Handle(
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|e| format!("événement de l'aide : {e}"))?,
    ));
    let (envoi, demandes) = channel();
    let signal = Arc::clone(&evenement);
    std::thread::spawn(move || lire_demandes(&envoi, &signal));

    // Fenêtre invisible, propriétaire du presse-papiers : sans elle, `SetClipboardData` échoue
    // après `EmptyClipboard`
    // SAFETY: classe prédéfinie, fenêtre « messages seulement », détruite à la fin.
    let fenetre = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!(""),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .map_err(|e| format!("fenêtre du presse-papiers : {e}"))?;
    let resultat = boucle(fenetre, &evenement, &demandes);
    // SAFETY: fenêtre créée ci-dessus par ce fil.
    let _ = unsafe { DestroyWindow(fenetre) };
    resultat
}

/// Fil de lecture : chaque demande passe au fil de la fenêtre, réveillé par l'événement
fn lire_demandes(envoi: &Sender<Demande>, signal: &Handle) {
    let mut entree = std::io::stdin().lock();
    loop {
        let demande = lire_demande(&mut entree);
        let fin = matches!(demande, Demande::Fin | Demande::Erreur(_));
        let envoyee = envoi.send(demande).is_ok();
        // SAFETY: événement valide, gardé ouvert par l'`Arc` de ce fil.
        let _ = unsafe { SetEvent(signal.0) };
        if fin || !envoyee {
            return;
        }
    }
}

fn lire_demande(entree: &mut impl BufRead) -> Demande {
    let mut ligne = String::new();
    match entree.by_ref().take(64).read_line(&mut ligne) {
        Ok(0) => return Demande::Fin,
        Ok(_) => {}
        Err(e) => return Demande::Erreur(e.to_string()),
    }
    match ligne.trim_end() {
        "seq" => Demande::Seq,
        "lire" => Demande::Lire,
        demande => match demande
            .strip_prefix("ecrire ")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n <= TEXTE_MAX)
        {
            Some(n) => {
                let mut octets = vec![0u8; n];
                match entree.read_exact(&mut octets) {
                    Ok(()) => Demande::Ecrire(octets),
                    Err(_) => Demande::Erreur("texte incomplet".into()),
                }
            }
            None => Demande::Erreur("demande inconnue".into()),
        },
    }
}

/// Fil de la fenêtre : il traite ses messages en attendant les demandes. Propriétaire du
/// presse-papiers après une écriture, elle reçoit `WM_DESTROYCLIPBOARD` dès qu'une autre appli
/// copie ; sans réponse, cette appli attendait 5 s (constaté le 2026-12-03).
fn boucle(fenetre: HWND, evenement: &Handle, demandes: &Receiver<Demande>) -> Result<(), String> {
    let mut sortie = std::io::stdout().lock();
    loop {
        // SAFETY: un handle valide, gardé ouvert par l'appelant.
        let attente = unsafe {
            MsgWaitForMultipleObjects(Some(&[evenement.0]), false, INFINITE, QS_ALLINPUT)
        };
        if attente == WAIT_FAILED {
            return Err(format!(
                "attente de l'aide : {}",
                windows::core::Error::from_thread()
            ));
        }
        let mut message = MSG::default();
        // SAFETY: messages des fenêtres de ce fil, traités un par un.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: message rendu par PeekMessageW ci-dessus.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        while let Ok(demande) = demandes.try_recv() {
            let reponse: Vec<u8> = match demande {
                Demande::Fin => return Ok(()),
                Demande::Erreur(e) => return Err(e),
                // SAFETY: fonction sans paramètre.
                Demande::Seq => {
                    format!("seq {}\n", unsafe { GetClipboardSequenceNumber() }).into_bytes()
                }
                Demande::Lire => match lire(fenetre) {
                    Ok(texte) => {
                        let mut r = format!("texte {}\n", texte.len()).into_bytes();
                        r.extend_from_slice(texte.as_bytes());
                        r
                    }
                    Err(e) => format!("erreur {e}\n").into_bytes(),
                },
                Demande::Ecrire(octets) => {
                    let r = String::from_utf8(octets)
                        .map_err(|_| "texte illisible".to_owned())
                        .and_then(|t| ecrire(fenetre, &t));
                    match r {
                        Ok(()) => b"ok\n".to_vec(),
                        Err(e) => format!("erreur {e}\n").into_bytes(),
                    }
                }
            };
            sortie
                .write_all(&reponse)
                .and_then(|()| sortie.flush())
                .map_err(|e| e.to_string())?;
        }
    }
}

/// Ouvre le presse-papiers ; une autre appli peut le tenir un instant : 20 essais en 1 s
fn ouvrir(fenetre: HWND) -> Result<(), String> {
    for _ in 0..20 {
        // SAFETY: fenêtre valide de ce fil.
        if unsafe { OpenClipboard(Some(fenetre)) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("presse-papiers occupé".into())
}

fn lire(fenetre: HWND) -> Result<String, String> {
    ouvrir(fenetre)?;
    // SAFETY: presse-papiers ouvert par ce fil ; la mémoire rendue lui appartient, lue seulement
    // entre GlobalLock et GlobalUnlock, dans la taille de l'objet.
    let texte = unsafe {
        match GetClipboardData(u32::from(CF_UNICODETEXT.0)) {
            Err(_) => String::new(),
            Ok(h) => {
                let memoire = windows::Win32::Foundation::HGLOBAL(h.0);
                let p = GlobalLock(memoire).cast::<u16>();
                if p.is_null() {
                    String::new()
                } else {
                    let max = GlobalSize(memoire) / 2;
                    let unites = std::slice::from_raw_parts(p, max);
                    let fin = unites.iter().position(|&u| u == 0).unwrap_or(max);
                    let t = String::from_utf16_lossy(&unites[..fin]);
                    let _ = GlobalUnlock(memoire);
                    t
                }
            }
        }
    };
    // SAFETY: ouvert ci-dessus.
    let _ = unsafe { CloseClipboard() };
    if texte.len() > TEXTE_MAX {
        return Err("texte trop long".into());
    }
    Ok(texte)
}

fn ecrire(fenetre: HWND, texte: &str) -> Result<(), String> {
    let unites: Vec<u16> = texte.encode_utf16().chain(std::iter::once(0)).collect();
    let taille = unites.len() * 2;
    // SAFETY: allocation de la bonne taille, remplie entre GlobalLock et GlobalUnlock ; après
    // SetClipboardData réussi, elle appartient au système, sinon elle est libérée ici.
    unsafe {
        let memoire = GlobalAlloc(GMEM_MOVEABLE, taille).map_err(|e| e.to_string())?;
        let p = GlobalLock(memoire).cast::<u16>();
        if p.is_null() {
            let _ = GlobalFree(Some(memoire));
            return Err("mémoire du presse-papiers".into());
        }
        std::ptr::copy_nonoverlapping(unites.as_ptr(), p, unites.len());
        let _ = GlobalUnlock(memoire);
        if let Err(e) = ouvrir(fenetre) {
            let _ = GlobalFree(Some(memoire));
            return Err(e);
        }
        let pose = EmptyClipboard()
            .and_then(|()| SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memoire.0))));
        let _ = CloseClipboard();
        if let Err(e) = pose {
            let _ = GlobalFree(Some(memoire));
            return Err(format!("presse-papiers : {e}"));
        }
    }
    Ok(())
}

// --- Côté service ---

/// Handle fermé à la fin
struct Handle(HANDLE);
// SAFETY: handle noyau (processus, tâche), utilisable depuis n'importe quel fil.
unsafe impl Send for Handle {}
// SAFETY: idem, aucune donnée Rust derrière le handle.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: handle possédé, fermé une fois.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

enum Reponse {
    Seq(u32),
    Texte(String),
    Ok,
    Erreur(String),
}

enum Processus {
    /// Lancée par le service dans la session de la console
    Session(Handle),
    /// Lancée par ce processus, dans sa session (essais sans droits)
    Enfant(std::process::Child),
}

/// L'aide en marche
struct Aide {
    session: u32,
    processus: Processus,
    entree: File,
    reponses: Receiver<Reponse>,
}

impl Drop for Aide {
    fn drop(&mut self) {
        match &mut self.processus {
            Processus::Session(h) => {
                // SAFETY: handle du processus possédé ; l'arrêter s'il tourne encore.
                let _ = unsafe { TerminateProcess(h.0, 0) };
            }
            Processus::Enfant(c) => {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

/// Presse-papiers de la session de la console, vu du service
pub struct Agent {
    /// Objet tâche de l'aide ; `None` : aide lancée par ce processus, dans sa session
    tache: Option<Handle>,
    aide: Mutex<Option<Aide>>,
}

impl Agent {
    pub fn nouveau() -> Result<Self, String> {
        Ok(Self {
            tache: Some(Handle(tache()?)),
            aide: Mutex::new(None),
        })
    }

    /// Aide lancée par ce processus, dans sa propre session (client et serveur d'essai, sans
    /// droits d'administrateur)
    pub fn local() -> Self {
        Self {
            tache: None,
            aide: Mutex::new(None),
        }
    }

    fn demander(&self, demande: &[u8]) -> Result<Reponse, String> {
        let session = match &self.tache {
            // SAFETY: fonction sans paramètre.
            Some(_) => unsafe { WTSGetActiveConsoleSessionId() },
            None => 0,
        };
        if session == u32::MAX {
            return Err("aucune session à la console".into());
        }
        let mut place = self.aide.lock().map_err(|_| "verrou du presse-papiers")?;
        if place.as_ref().is_some_and(|a| a.session != session) {
            *place = None;
        }
        if place.is_none() {
            *place = Some(match &self.tache {
                Some(t) => lancer(session, t.0)?,
                None => lancer_enfant()?,
            });
        }
        let Some(aide) = place.as_mut() else {
            return Err("aide du presse-papiers absente".into());
        };
        let reponse = aide
            .entree
            .write_all(demande)
            .and_then(|()| aide.entree.flush())
            .map_err(|e| format!("aide du presse-papiers : {e}"))
            .and_then(|()| match aide.reponses.recv_timeout(DELAI) {
                Ok(r) => Ok(r),
                Err(RecvTimeoutError::Timeout) => Err("aide du presse-papiers sans réponse".into()),
                Err(RecvTimeoutError::Disconnected) => Err("aide du presse-papiers arrêtée".into()),
            });
        if reponse.is_err() {
            // Relancée à la prochaine demande
            *place = None;
        }
        reponse
    }
}

impl crate::collage::PressePapiers for Agent {
    fn sequence(&self) -> Result<u32, String> {
        match self.demander(b"seq\n")? {
            Reponse::Seq(n) => Ok(n),
            Reponse::Erreur(e) => Err(e),
            _ => Err("réponse inattendue de l'aide".into()),
        }
    }

    fn lire(&self) -> Result<String, String> {
        match self.demander(b"lire\n")? {
            Reponse::Texte(t) => Ok(t),
            Reponse::Erreur(e) => Err(e),
            _ => Err("réponse inattendue de l'aide".into()),
        }
    }

    fn ecrire(&self, texte: &str) -> Result<(), String> {
        let mut demande = format!("ecrire {}\n", texte.len()).into_bytes();
        demande.extend_from_slice(texte.as_bytes());
        match self.demander(&demande)? {
            Reponse::Ok => Ok(()),
            Reponse::Erreur(e) => Err(e),
            _ => Err("réponse inattendue de l'aide".into()),
        }
    }
}

/// Lit les réponses de l'aide jusqu'à la fin de sa sortie
fn lire_reponses(sortie: File, envoi: std::sync::mpsc::Sender<Reponse>) {
    let mut sortie = BufReader::new(sortie);
    loop {
        let mut ligne = String::new();
        match (&mut sortie).take(4096).read_line(&mut ligne) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let ligne = ligne.trim_end();
        let reponse = if ligne == "ok" {
            Reponse::Ok
        } else if let Some(n) = ligne.strip_prefix("seq ").and_then(|n| n.parse().ok()) {
            Reponse::Seq(n)
        } else if let Some(n) = ligne
            .strip_prefix("texte ")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n <= TEXTE_MAX)
        {
            let mut octets = vec![0u8; n];
            if sortie.read_exact(&mut octets).is_err() {
                return;
            }
            Reponse::Texte(String::from_utf8_lossy(&octets).into_owned())
        } else if let Some(e) = ligne.strip_prefix("erreur ") {
            Reponse::Erreur(e.to_owned())
        } else {
            return;
        };
        if envoi.send(reponse).is_err() {
            return;
        }
    }
}

/// Objet tâche de l'aide : elle s'arrête avec le service
fn tache() -> Result<HANDLE, String> {
    // SAFETY: tâche anonyme ; structure de limites à la bonne taille.
    unsafe {
        let tache =
            CreateJobObjectW(None, PCWSTR::null()).map_err(|e| format!("objet tâche : {e}"))?;
        let mut limites = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limites.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(e) = SetInformationJobObject(
            tache,
            JobObjectExtendedLimitInformation,
            (&raw const limites).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) {
            let _ = CloseHandle(tache);
            return Err(format!("limites de l'objet tâche : {e}"));
        }
        Ok(tache)
    }
}

/// Tube anonyme : (lecture, écriture) ; seule l'extrémité de l'aide s'hérite
fn tube(aide_lit: bool) -> Result<(HANDLE, HANDLE), String> {
    let securite = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let (mut lecture, mut ecriture) = (HANDLE::default(), HANDLE::default());
    // SAFETY: sorties dans des variables locales ; attributs valides pendant l'appel.
    unsafe {
        CreatePipe(&mut lecture, &mut ecriture, Some(&securite), 0)
            .map_err(|e| format!("tube : {e}"))?;
        let du_service = if aide_lit { ecriture } else { lecture };
        if let Err(e) = SetHandleInformation(du_service, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) {
            let _ = CloseHandle(lecture);
            let _ = CloseHandle(ecriture);
            return Err(format!("tube : {e}"));
        }
    }
    Ok((lecture, ecriture))
}

/// Lance `accio-pc presse-papiers` comme enfant de ce processus
fn lancer_enfant() -> Result<Aide, String> {
    use std::os::windows::io::OwnedHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut enfant = Command::new(exe)
        .arg("presse-papiers")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("aide du presse-papiers : {e}"))?;
    let (Some(entree), Some(sortie)) = (enfant.stdin.take(), enfant.stdout.take()) else {
        let _ = enfant.kill();
        return Err("aide du presse-papiers : tubes absents".into());
    };
    let entree = File::from(OwnedHandle::from(entree));
    let sortie = File::from(OwnedHandle::from(sortie));
    let (envoi, reponses) = channel();
    std::thread::spawn(move || lire_reponses(sortie, envoi));
    Ok(Aide {
        session: 0,
        processus: Processus::Enfant(enfant),
        entree,
        reponses,
    })
}

/// Lance `accio-pc presse-papiers` dans la session `session`, sous le compte système
fn lancer(session: u32, tache: HANDLE) -> Result<Aide, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let jeton = Handle(crate::service::jeton_pour_session(session)?);
    let (entree_aide, entree) = tube(true)?;
    let (entree_aide, entree) = (Handle(entree_aide), Handle(entree));
    let (sortie, sortie_aide) = tube(false)?;
    let (sortie, sortie_aide) = (Handle(sortie), Handle(sortie_aide));

    let large = |t: &str| -> Vec<u16> { t.encode_utf16().chain(std::iter::once(0)).collect() };
    let exe_w = large(&exe.to_string_lossy());
    let mut ligne = large(&format!("\"{}\" presse-papiers", exe.display()));
    let mut bureau = large("winsta0\\default");

    // Deux attributs : handles hérités (les extrémités de l'aide seulement) et objet tâche
    let mut taille = 0usize;
    // SAFETY: premier appel pour connaître la taille (il échoue exprès).
    let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut taille) };
    let mut tampon = vec![0u8; taille];
    let liste = LPPROC_THREAD_ATTRIBUTE_LIST(tampon.as_mut_ptr().cast());
    let heritables = [entree_aide.0, sortie_aide.0];
    let taches = [tache];
    // SAFETY: tampon de la taille demandée ; valeurs vivantes jusqu'à CreateProcessAsUserW.
    unsafe {
        InitializeProcThreadAttributeList(Some(liste), 2, None, &mut taille)
            .map_err(|e| e.to_string())?;
    }
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: liste initialisée ; chaînes terminées par un zéro ; structure étendue valide.
    let cree = unsafe {
        UpdateProcThreadAttribute(
            liste,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(heritables.as_ptr().cast()),
            size_of_val(&heritables),
            None,
            None,
        )
        .and_then(|()| {
            UpdateProcThreadAttribute(
                liste,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                Some(taches.as_ptr().cast()),
                size_of_val(&taches),
                None,
                None,
            )
        })
        .and_then(|()| {
            let mut demarrage = STARTUPINFOEXW::default();
            demarrage.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            demarrage.StartupInfo.lpDesktop = PWSTR(bureau.as_mut_ptr());
            demarrage.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            demarrage.StartupInfo.hStdInput = entree_aide.0;
            demarrage.StartupInfo.hStdOutput = sortie_aide.0;
            demarrage.lpAttributeList = liste;
            CreateProcessAsUserW(
                Some(jeton.0),
                PCWSTR(exe_w.as_ptr()),
                Some(PWSTR(ligne.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                None,
                PCWSTR::null(),
                (&raw const demarrage).cast::<STARTUPINFOW>(),
                &mut info,
            )
        })
    };
    // SAFETY: liste initialisée ci-dessus, libérée une fois.
    unsafe { DeleteProcThreadAttributeList(liste) };
    cree.map_err(|e| format!("aide du presse-papiers : {e}"))?;
    let processus = Processus::Session(Handle(info.hProcess));
    drop(Handle(info.hThread));
    // Les extrémités de l'aide se ferment ici (`drop`) : la fin de l'aide ferme les tubes
    drop((entree_aide, sortie_aide, jeton));
    // SAFETY: handles de tube possédés, confiés une fois chacun à un `File`.
    let (entree, sortie) = unsafe {
        let e = File::from_raw_handle(entree.0.0);
        let s = File::from_raw_handle(sortie.0.0);
        std::mem::forget(entree);
        std::mem::forget(sortie);
        (e, s)
    };
    let (envoi, reponses) = channel();
    std::thread::spawn(move || lire_reponses(sortie, envoi));
    Ok(Aide {
        session,
        processus,
        entree,
        reponses,
    })
}

#[cfg(test)]
mod tests {
    use super::{Demande, lire_demande};

    fn demandes(entree: &[u8]) -> Vec<String> {
        let mut lecteur = entree;
        let mut vues = Vec::new();
        loop {
            let d = lire_demande(&mut lecteur);
            let fin = matches!(d, Demande::Fin | Demande::Erreur(_));
            vues.push(match d {
                Demande::Seq => "seq".to_owned(),
                Demande::Lire => "lire".to_owned(),
                Demande::Ecrire(o) => format!("ecrire {}", String::from_utf8_lossy(&o)),
                Demande::Fin => "fin".to_owned(),
                Demande::Erreur(e) => format!("erreur {e}"),
            });
            if fin {
                return vues;
            }
        }
    }

    #[test]
    fn demandes_de_l_aide() {
        assert_eq!(
            demandes("seq\nlire\necrire 6\nhé\nxxseq\n".as_bytes()),
            ["seq", "lire", "ecrire hé\nxx", "seq", "fin"]
        );
        assert_eq!(demandes(b"ecrire 5\nabc"), ["erreur texte incomplet"]);
        assert_eq!(demandes(b"bidule\n"), ["erreur demande inconnue"]);
        assert_eq!(
            demandes(format!("ecrire {}\n", super::TEXTE_MAX + 1).as_bytes()),
            ["erreur demande inconnue"]
        );
        // Ligne de plus de 64 octets : coupée, donc inconnue
        assert_eq!(demandes(&[b'a'; 100]), ["erreur demande inconnue"]);
    }
}
