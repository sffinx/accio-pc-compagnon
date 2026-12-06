//! Commandes Windows sans fenêtre, arguments séparés, délai et sorties bornés.

use std::ffi::OsStr;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::PCWSTR;

const SORTIE_MAX: u64 = 256 * 1024;

pub(crate) struct Tache(pub(crate) HANDLE);
impl Drop for Tache {
    fn drop(&mut self) {
        // SÛRETÉ : handle possédé, fermé une fois ; arrête les descendants encore vivants.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Sortie {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn lire(flux: impl Read) -> Result<Vec<u8>, String> {
    let mut octets = Vec::new();
    flux.take(SORTIE_MAX + 1)
        .read_to_end(&mut octets)
        .map_err(|e| format!("Lecture de la sortie : {e}"))?;
    if octets.len() as u64 > SORTIE_MAX {
        return Err("Sortie de commande trop longue.".into());
    }
    Ok(octets)
}

pub fn executer(exe: &Path, arguments: &[&OsStr], delai: Duration) -> Result<Sortie, String> {
    let millisecondes =
        u32::try_from(delai.as_millis()).map_err(|_| "Délai de commande invalide.")?;
    if millisecondes == 0 || millisecondes == u32::MAX {
        return Err("Délai de commande invalide.".into());
    }
    let tache = Tache::nouvelle()?;
    lancer_dans_tache(exe, arguments, millisecondes, tache)
}

impl Tache {
    pub(crate) fn nouvelle() -> Result<Self, String> {
        // SÛRETÉ : création sans nom ; handle libéré par Tache.
        let tache = Tache(
            unsafe { CreateJobObjectW(None, PCWSTR::null()) }
                .map_err(|e| format!("Création de la tâche : {e}"))?,
        );
        let mut limites = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limites.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SÛRETÉ : structure locale de la taille annoncée, tâche ouverte ci-dessus.
        unsafe {
            SetInformationJobObject(
                tache.0,
                JobObjectExtendedLimitInformation,
                (&raw const limites).cast(),
                size_of_val(&limites) as u32,
            )
        }
        .map_err(|e| format!("Limites de la tâche : {e}"))?;
        Ok(tache)
    }
}

fn lancer_dans_tache(
    exe: &Path,
    arguments: &[&OsStr],
    millisecondes: u32,
    tache: Tache,
) -> Result<Sortie, String> {
    let mut enfant = Command::new(exe)
        .current_dir(exe.parent().ok_or("Dossier de la commande absent.")?)
        .args(arguments)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Lancement de la commande : {e}"))?;
    let processus = HANDLE(enfant.as_raw_handle());
    // SÛRETÉ : handles possédés par l'enfant et la tâche pendant l'appel.
    if let Err(e) = unsafe { AssignProcessToJobObject(tache.0, processus) } {
        let _ = enfant.kill();
        let _ = enfant.wait();
        return Err(format!("Rattachement de la commande à sa tâche : {e}"));
    }
    let stdout = enfant.stdout.take().ok_or("Sortie standard absente.")?;
    let stderr = enfant.stderr.take().ok_or("Sortie d'erreur absente.")?;
    let lecture = std::thread::spawn(move || lire(stdout));
    let erreurs = std::thread::spawn(move || lire(stderr));
    // SÛRETÉ : processus ouvert jusqu'à la fin de la fonction ; attente bornée.
    let attente = unsafe { WaitForSingleObject(processus, millisecondes) };
    drop(tache);
    let fin = enfant
        .wait()
        .map_err(|e| format!("Fin de la commande : {e}"));
    let stdout = lecture
        .join()
        .map_err(|_| "Lecture de sortie interrompue.")?;
    let stderr = erreurs
        .join()
        .map_err(|_| "Lecture d'erreur interrompue.")?;
    if attente == WAIT_TIMEOUT {
        return Err("Délai de commande dépassé ; processus et descendants arrêtés.".into());
    }
    if attente != WAIT_OBJECT_0 {
        return Err("Attente de commande impossible.".into());
    }
    Ok(Sortie {
        code: fin?.code().ok_or("Code de fin de commande absent.")?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commande_bornee_sans_interpretation_des_arguments() {
        let exe = Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
        let r = executer(
            exe,
            &[
                OsStr::new("-NoProfile"),
                OsStr::new("-Command"),
                OsStr::new("[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); [Console]::Write('été'); exit 7"),
            ],
            Duration::from_secs(10),
        )
        .expect("commande");
        assert_eq!(r.code, 7);
        assert_eq!(String::from_utf8(r.stdout).expect("UTF-8"), "été");
        let r = executer(
            exe,
            &[
                OsStr::new("-NoProfile"),
                OsStr::new("-Command"),
                OsStr::new("Start-Sleep -Seconds 30"),
            ],
            Duration::from_millis(100),
        );
        assert!(r.is_err_and(|e| e.contains("Délai")));
    }
}
