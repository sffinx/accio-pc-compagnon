//! Dossiers réservés au système et aux administrateurs, sous `ProgramData`.
//!
//! N'importe quel compte peut créer un dossier dans `ProgramData`. Un compte qui créerait
//! `ProgramData\Accio PC` avant l'installation en serait le propriétaire, et un propriétaire peut
//! toujours changer les droits : il pourrait lire la clé du PC dans le réseau ou réécrire les
//! réglages. Chaque dossier est donc créé avec son propriétaire (Administrateurs) et ses droits.
//! S'il existe déjà, il doit appartenir au système ou aux administrateurs et ne pas être un lien,
//! sinon refus ; ses droits sont alors réappliqués.

use std::os::windows::fs::MetadataExt as _;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::core::{BOOL, PCWSTR};

/// Système et administrateurs seulement, hérité par le contenu ; propriétaire Administrateurs.
/// `ProgramData\Accio PC` et l'état du pont réseau (clé du PC dans le réseau).
pub const SYSTEME: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Crée `chemin` (son parent doit exister) avec le descripteur `sddl`, ou, s'il existe déjà,
/// vérifie son propriétaire et réapplique ses droits
pub fn proteger(chemin: &Path, sddl: &str) -> Result<(), String> {
    proteger_avec_proprietaire(chemin, sddl, false)
}

/// Stockage autonome : propriétaire et droits du compte courant, jamais ceux du service.
pub(crate) fn proteger_compte(chemin: &Path) -> Result<(), String> {
    let sid = crate::canal::sid_du_processus().ok_or("Compte Windows inconnu.")?;
    proteger_avec_proprietaire(
        chemin,
        &format!("O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})"),
        true,
    )
}

fn proteger_avec_proprietaire(chemin: &Path, sddl: &str, compte: bool) -> Result<(), String> {
    let descripteur = Descripteur::depuis(sddl)?;
    let nom = large(chemin);
    let attributs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descripteur.0.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: chemin terminé par un zéro ; descripteur valide jusqu'à la fin de la fonction.
    match unsafe { CreateDirectoryW(PCWSTR(nom.as_ptr()), Some(&attributs)) } {
        Ok(()) => return Ok(()),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
        Err(e) => return Err(format!("{} : {e}", chemin.display())),
    }

    // Déjà là : un vrai dossier, pas un lien vers ailleurs
    let meta =
        std::fs::symlink_metadata(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!(
            "{} n'est pas un dossier ordinaire : refusé",
            chemin.display()
        ));
    }
    if compte {
        verifier_compte(&nom, &descripteur)?;
    } else {
        verifier_proprietaire(chemin, &nom)?;
    }
    // Droits réappliqués, protégés : rien n'est hérité de ProgramData
    appliquer_descripteur(chemin, &nom, &descripteur)
}

fn verifier_compte(nom: &[u16], attendu: &Descripteur) -> Result<(), String> {
    use windows::Win32::Security::{EqualSid, GetSecurityDescriptorOwner};
    let mut voulu = PSID::default();
    let mut defaut = BOOL(0);
    // SAFETY: descripteur valide pendant la comparaison des SID.
    unsafe { GetSecurityDescriptorOwner(attendu.0, &mut voulu, &mut defaut) }
        .map_err(|e| format!("Propriétaire attendu : {e}"))?;
    let mut actuel = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: nom terminé par zéro ; allocation Windows libérée après comparaison.
    unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(nom.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut actuel),
            None,
            None,
            None,
            &mut sd,
        )
    }
    .ok()
    .map_err(|e| format!("Propriétaire du profil : {e}"))?;
    // SAFETY: les deux SID pointent dans des descripteurs encore alloués.
    let meme = unsafe { EqualSid(actuel, voulu) }.is_ok();
    // SAFETY: allocation rendue par GetNamedSecurityInfoW, libérée une seule fois.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    if meme {
        Ok(())
    } else {
        Err("Le profil autonome appartient à un autre compte.".into())
    }
}

/// Applique les droits `sddl` (protégés : rien d'hérité) à un fichier ou un dossier existant
pub fn appliquer(chemin: &Path, sddl: &str) -> Result<(), String> {
    appliquer_descripteur(chemin, &large(chemin), &Descripteur::depuis(sddl)?)
}

fn appliquer_descripteur(
    chemin: &Path,
    nom: &[u16],
    descripteur: &Descripteur,
) -> Result<(), String> {
    let mut present = BOOL(0);
    let mut defaut = BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: descripteur valide ; sorties dans des variables locales (la liste reste dans le
    // descripteur, libéré après SetNamedSecurityInfoW).
    unsafe { GetSecurityDescriptorDacl(descripteur.0, &mut present, &mut dacl, &mut defaut) }
        .map_err(|e| format!("droits attendus : {e}"))?;
    // SAFETY: chemin terminé par un zéro ; liste de droits valide pendant l'appel.
    let r = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(nom.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if r.is_err() {
        return Err(format!(
            "droits de {} : {}",
            chemin.display(),
            windows::core::Error::from_hresult(r.to_hresult())
        ));
    }
    Ok(())
}

/// Propriétaire : le système ou les administrateurs, sinon refus
fn verifier_proprietaire(chemin: &Path, nom: &[u16]) -> Result<(), String> {
    let mut proprietaire = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: chemin terminé par un zéro ; descripteur alloué par Windows, libéré ci-dessous.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(nom.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut proprietaire),
            None,
            None,
            None,
            &mut sd,
        )
    };
    if r.is_err() {
        return Err(format!(
            "propriétaire de {} : {}",
            chemin.display(),
            windows::core::Error::from_hresult(r.to_hresult())
        ));
    }
    // SAFETY: `proprietaire` pointe dans `sd`, encore alloué.
    let admis = unsafe {
        IsWellKnownSid(proprietaire, WinLocalSystemSid).as_bool()
            || IsWellKnownSid(proprietaire, WinBuiltinAdministratorsSid).as_bool()
    };
    // SAFETY: descripteur alloué par GetNamedSecurityInfoW, libéré une fois.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    if admis {
        Ok(())
    } else {
        Err(format!(
            "{} appartient à un autre compte que le système ou les administrateurs : refusé (le supprimer, puis réessayer)",
            chemin.display()
        ))
    }
}

/// Descripteur de sécurité lu d'un texte SDDL, libéré en fin de portée
struct Descripteur(PSECURITY_DESCRIPTOR);

impl Descripteur {
    fn depuis(sddl: &str) -> Result<Self, String> {
        let texte: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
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
        .map_err(|e| format!("droits « {sddl} » : {e}"))?;
        Ok(Self(sd))
    }
}

impl Drop for Descripteur {
    fn drop(&mut self) {
        // SAFETY: alloué par ConvertString…, libéré une seule fois.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

fn large(chemin: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    chemin
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dossier_temporaire(nom: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("accio-dossiers-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Un dossier créé par un compte ordinaire (ici : celui des essais, sans élévation) est refusé
    #[test]
    fn dossier_d_un_autre_compte_refuse() {
        let d = dossier_temporaire("compte");
        std::fs::create_dir(&d).expect("création");
        // Lancé élevé, le propriétaire serait Administrateurs : rien à vérifier alors
        let mut proprietaire = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let nom = large(&d);
        // SAFETY: comme dans verifier_proprietaire.
        let eleve = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(nom.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut proprietaire),
                None,
                None,
                None,
                &mut sd,
            )
            .is_ok()
                && IsWellKnownSid(proprietaire, WinBuiltinAdministratorsSid).as_bool()
        };
        if !sd.0.is_null() {
            // SAFETY: alloué par GetNamedSecurityInfoW.
            unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        }
        if !eleve {
            let e = proteger(&d, SYSTEME).expect_err("dossier d'un autre compte accepté");
            assert!(e.contains("appartient à un autre compte"), "{e}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Une jonction (lien vers un autre dossier) est refusée
    #[test]
    fn jonction_refusee() {
        let cible = dossier_temporaire("cible");
        let lien = dossier_temporaire("lien");
        std::fs::create_dir(&cible).expect("cible");
        let fait = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&lien)
            .arg(&cible)
            .output()
            .expect("mklink");
        assert!(fait.status.success(), "jonction non créée");
        let e = proteger(&lien, SYSTEME).expect_err("jonction acceptée");
        assert!(e.contains("pas un dossier ordinaire"), "{e}");
        let _ = std::fs::remove_dir(&lien);
        let _ = std::fs::remove_dir_all(&cible);
    }

    #[test]
    fn sddl_valide() {
        assert!(Descripteur::depuis(SYSTEME).is_ok());
        assert!(Descripteur::depuis("pas du SDDL").is_err());
    }
}
