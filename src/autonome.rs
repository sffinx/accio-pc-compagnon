//! Hébergement dans le compte connecté. Le service reste prioritaire.
use crate::{canal, coeur, collage, config_moteur, installation_windows, ports, reseau};
use std::io::{Read, Write};
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::JobObjects::AssignProcessToJobObject;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::{
    CreateMutexExW, ReleaseMutex, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, IsUserAnAdmin};
use windows::core::{PWSTR, w};
use windows_service::service::{ServiceAccess, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

mod natif;

pub fn service_actif() -> Result<bool, String> {
    let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| crate::service::erreur_systeme("Consultation des services", e))?;
    let service = match scm.open_service("AccioPC", ServiceAccess::QUERY_STATUS) {
        Ok(s) => s,
        Err(e) if crate::service::absent(&e) => return Ok(false),
        Err(e) => {
            return Err(crate::service::erreur_systeme(
                "Consultation du service Accio PC",
                e,
            ));
        }
    };
    service
        .query_status()
        .map(|s| s.current_state != ServiceState::Stopped)
        .map_err(|e| crate::service::erreur_systeme("État du service Accio PC", e))
}

// Un seul hébergeur sur le PC, y compris pendant le passage de relais.
// SYNCHRONIZE et MUTEX_MODIFY_STATE suffisent pour attendre et libérer le mutex.
pub(crate) struct Exclusivite(canal::Possede);
impl Exclusivite {
    pub(crate) fn prendre(delai_ms: u32) -> Result<Option<Self>, String> {
        let sd = canal::Descripteur::depuis("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x100001;;;IU)")?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0.0,
            bInheritHandle: false.into(),
        };
        // SÛRETÉ : le descripteur vit pendant la création ; le handle reste sur ce fil.
        let mutex = canal::Possede(
            unsafe { CreateMutexExW(Some(&sa), w!("Global\\AccioPC.Hebergement.1"), 0, 0x100001) }
                .map_err(|e| format!("Exclusivité de l’hébergement : {e}"))?,
        );
        match unsafe { WaitForSingleObject(mutex.0, delai_ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Self(mutex))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err("Attente du passage de relais impossible.".into()),
        }
    }
}
impl Drop for Exclusivite {
    fn drop(&mut self) {
        // SÛRETÉ : seul le fil qui a obtenu le mutex le libère.
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

fn session_ouverte() -> Result<bool, String> {
    let id = canal::session_du_processus();
    Ok(console_deverrouillee()? == Some(id))
}

pub(crate) fn console_deverrouillee() -> Result<Option<u32>, String> {
    // SÛRETÉ : Windows retourne directement le numéro de console.
    let id = unsafe { WTSGetActiveConsoleSessionId() };
    if id == 0 || id == u32::MAX {
        return Ok(None);
    }
    let mut buffer = PWSTR::null();
    let mut taille = 0;
    // SÛRETÉ : Windows alloue puis libère la structure ; vérification avant lecture.
    unsafe { WTSQuerySessionInformationW(None, id, WTSSessionInfoEx, &mut buffer, &mut taille) }
        .map_err(|e| format!("État de la session interactive : {e}"))?;
    let resultat = if taille as usize >= size_of::<WTSINFOEXW>() && !buffer.is_null() {
        let info = unsafe { &*buffer.0.cast::<WTSINFOEXW>() };
        if info.Level != 1 {
            Err("Format d’état de session inconnu.")
        } else {
            let session = unsafe { info.Data.WTSInfoExLevel1 };
            Ok((session.SessionState == WTSActive
                && session.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32)
                .then_some(id))
        }
    } else {
        Err("État de session incomplet.")
    };
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    resultat.map_err(String::from)
}

fn sans_elevation() -> Result<(), String> {
    if unsafe { IsUserAnAdmin() }.as_bool() || canal::session_du_processus() == 0 {
        return Err("Ouvrez Accio PC depuis votre session, sans élévation.".into());
    }
    Ok(())
}

pub fn demarrer() -> Result<(), String> {
    sans_elevation()?;
    let mut hebergeur: Option<Hebergeur> = None;
    loop {
        if service_actif()? || !session_ouverte()? {
            drop(hebergeur.take());
        } else if let Some(actif) = &mut hebergeur {
            if let Some(fin) = actif.enfant.try_wait().map_err(|e| e.to_string())? {
                return Err(format!(
                    "Hébergement autonome interrompu ({fin}). Consultez autonome.log."
                ));
            }
        } else if let Some(exclusivite) = Exclusivite::prendre(0)?
            && !service_actif()?
        {
            hebergeur = Some(Hebergeur::lancer(exclusivite)?);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

struct Hebergeur {
    enfant: Child,
    tache: Option<crate::processus::Tache>,
    _exclusivite: Exclusivite,
}
impl Hebergeur {
    fn lancer(exclusivite: Exclusivite) -> Result<Self, String> {
        let tache = crate::processus::Tache::nouvelle()?;
        let journal = ouvrir_journal(&profil()?.join("autonome.log"))?;
        let mut enfant = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .args(["application", "heberger"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(journal)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("Lancement de l’hébergement : {e}"))?;
        // Le fils attend l’octet d’autorisation avant de lancer un descendant.
        if let Err(e) = unsafe { AssignProcessToJobObject(tache.0, HANDLE(enfant.as_raw_handle())) }
        {
            let _ = enfant.kill();
            let _ = enfant.wait();
            return Err(format!("Protection de l’arbre de processus : {e}"));
        }
        let mut instance = Self {
            enfant,
            tache: Some(tache),
            _exclusivite: exclusivite,
        };
        instance
            .enfant
            .stdin
            .as_mut()
            .ok_or("Contrôle de l’hébergement absent.")?
            .write_all(b"A")
            .map_err(|e| format!("Autorisation de démarrage : {e}"))?;
        Ok(instance)
    }
}
impl Drop for Hebergeur {
    fn drop(&mut self) {
        drop(self.enfant.stdin.take());
        // SÛRETÉ : le processus reste ouvert jusqu’au retour de wait.
        let _ = unsafe { WaitForSingleObject(HANDLE(self.enfant.as_raw_handle()), 3000) };
        drop(self.tache.take());
        let _ = self.enfant.wait();
    }
}

fn profil() -> Result<PathBuf, String> {
    let chemin =
        installation_windows::dossiers::connu(&FOLDERID_LocalAppData)?.join("Accio PC - Autonome");
    crate::dossiers::proteger_compte(&chemin)?;
    Ok(chemin)
}

fn ouvrir_journal(chemin: &Path) -> Result<std::io::PipeWriter, String> {
    crate::journal::sortie(chemin.to_owned()).map_err(|e| format!("Journal autonome : {e}"))
}
struct Local(PathBuf);
impl coeur::Service for Local {
    fn relever_ecran(&self) -> Result<(), String> {
        Ok(())
    }
    fn relancer_moteur(&self) {}
    fn journal(&self, ligne: &str) {
        let _ = crate::journal::ecrire(&self.0, format!("{ligne}\n").as_bytes());
    }
}

pub fn heberger() -> Result<(), String> {
    sans_elevation()?;
    let mut autorisation = [0];
    std::io::stdin()
        .read_exact(&mut autorisation)
        .map_err(|e| e.to_string())?;
    if autorisation != *b"A" || service_actif()? || !session_ouverte()? {
        return Err("L’hébergement autonome n’est plus disponible.".into());
    }
    let racine = profil()?;
    let compagnon = std::env::current_exe().map_err(|e| e.to_string())?;
    let (paquet, moteur_natif) = installation_windows::appli::composants(&compagnon)?;
    let moteur = paquet.join("engine");
    let dossier = racine.join("Moteur");
    let journal = racine.join("autonome.log");
    let base = ports::base(&racine)?.0;
    let occupes = ports::pris(base);
    if !occupes.is_empty() {
        return Err(format!("Ports déjà occupés : {}.", occupes.join(", ")));
    }
    let config = if moteur_natif {
        natif::preparer(&racine, &dossier)?;
        None
    } else {
        Some(config_moteur::preparer_autonome(
            &config_moteur::Parametres {
                moteur: &moteur,
                identifiants: &dossier.join(config_moteur::FICHIER_IDENTIFIANTS),
                base,
                compagnon: &compagnon,
                detaille: false,
            },
        )?)
    };
    let mut commande = if moteur_natif {
        natif::commande(&moteur, &racine.join("Natif"), base)?
    } else {
        let mut commande = Command::new(moteur.join(config_moteur::EXECUTABLE));
        commande.arg(
            &config
                .as_ref()
                .ok_or("Configuration du moteur absente.")?
                .config,
        );
        commande
    };
    let resume = config
        .as_ref()
        .map(|c| c.resume.as_str())
        .unwrap_or("moteur natif du compte");
    let coeur = coeur::Coeur::nouveau(
        coeur::Config {
            racine: racine.clone(),
            journal: journal.clone(),
            moteur: moteur.clone(),
            moteur_natif,
            identifiants: config.as_ref().map(|c| c.identifiants.clone()),
            base,
            reseau: true,
            essai: false,
            autonome: true,
        },
        Box::new(Local(journal.clone())),
    );
    coeur.journal(&format!("Démarrage autonome, {resume}"));
    let mut enfant = MoteurCompte(
        commande
            .current_dir(&moteur)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(ouvrir_journal(&journal)?)
            .spawn()
            .map_err(|e| format!("Démarrage du moteur du compte : {e}"))?,
    );
    if moteur_natif {
        coeur.attendre_moteur_natif(racine.join("Natif"), base + 1);
    } else {
        coeur.moteur_lance();
    }
    let etat = coeur.clone();
    let log = coeur.clone();
    let pont = reseau::Pont::lancer(
        &reseau::Reglages {
            exe: &paquet.join(reseau::EXECUTABLE),
            dossier: &racine.join("Reseau"),
            nom: &std::env::var("COMPUTERNAME").map_err(|e| e.to_string())?,
            base,
            natif: moteur_natif,
        },
        move |e| etat.pont_etat(e),
        move |s| log.journal(s),
    )?;
    *coeur.pont.lock().map_err(|_| "Pont réseau inaccessible.")? = Some(pont);
    let hote = if moteur_natif {
        natif::canal(&coeur, &mut enfant.0, &racine, &dossier, base)?
    } else {
        collage::HoteService::nouveau(
            coeur.clone(),
            crate::presse_papiers::Agent::local(),
            dossier,
        )
    };
    let serveur = collage::Serveur::demarrer(
        Arc::new(hote),
        Arc::default(),
        (
            std::net::Ipv4Addr::UNSPECIFIED,
            ports::port(base, collage::ECART).ok_or("Port de collage invalide.")?,
        )
            .into(),
    )?;
    let arret = Arc::new(canal::evenement(true)?);
    let session = canal::evenement(false)?;
    let fil = canal::lancer(
        Arc::new(coeur::Canal(coeur.clone())),
        canal::Reglages {
            nom: canal::nom_compte()?,
            essai: true,
        },
        canal::Objet(arret.0),
        canal::Objet(session.0),
    );
    let signal = arret.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        let _ = unsafe { SetEvent(signal.0) };
    });
    let fin = (|| loop {
        // SÛRETÉ : le garde arret vit jusqu’à la fin du fil du canal.
        if unsafe { WaitForSingleObject(arret.0, 300) } == WAIT_OBJECT_0 {
            break Ok(());
        }
        if let Some(fin) = enfant.0.try_wait().map_err(|e| e.to_string())? {
            break Err(format!("Le moteur autonome s’est arrêté ({fin})."));
        }
        if !coeur
            .pont
            .lock()
            .map_err(|_| "Pont inaccessible.")?
            .as_mut()
            .is_some_and(|p| p.en_marche())
        {
            break Err("Le pont réseau autonome s’est arrêté.".into());
        }
    })();
    // SÛRETÉ : l’événement reste ouvert pendant la fermeture des clients.
    let _ = unsafe { SetEvent(arret.0) };
    coeur.moteur_arrete(fin.is_err());
    drop(enfant);
    serveur.arreter();
    let arret_pont = coeur
        .pont
        .lock()
        .map_err(|_| "Pont inaccessible.".to_owned())
        .and_then(|mut place| match place.take() {
            Some(mut pont) => pont.arreter(Duration::from_secs(2)),
            None => Ok(()),
        });
    fil.join()
        .map_err(|_| "Arrêt du canal du compte interrompu.")?;
    coeur.journal("Hébergement autonome arrêté");
    arret_pont.and(fin)
}

/// Même un échec au démarrage du pont ou du canal ferme le moteur du compte.
struct MoteurCompte(Child);
impl Drop for MoteurCompte {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
