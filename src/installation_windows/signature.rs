//! Authenticode : confiance Windows puis certificat d'éditeur présent dans la configuration.
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::Security::WinTrust::*;
use windows::core::PCWSTR;

fn editeur_admis(empreinte: &str, admis: &[String]) -> Result<(), String> {
    let valide = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !valide(empreinte) || admis.is_empty() || !admis.iter().all(|s| valide(s)) {
        return Err("Liste de certificats d'éditeur absente ou invalide.".into());
    }
    if !admis.iter().any(|s| s.eq_ignore_ascii_case(empreinte)) {
        return Err("Certificat d'éditeur non admis par la configuration.".into());
    }
    Ok(())
}

/// Isole la recherche des révocations de Windows dans un processus limité à 60 secondes.
pub fn verifier(exe: &Path, fichier: &Path, admis: &[String]) -> Result<(), String> {
    let mut args = vec![OsStr::new("verifier-signature"), fichier.as_os_str()];
    args.extend(admis.iter().map(OsStr::new));
    let sortie = crate::processus::executer(exe, &args, Duration::from_secs(60))?;
    if sortie.code != 0 {
        return Err(format!(
            "Signature Windows refusée : {}",
            String::from_utf8_lossy(&sortie.stderr).trim()
        ));
    }
    if sortie.stdout.trim_ascii() != b"OK" {
        return Err("Confirmation de la vérification Authenticode absente.".into());
    }
    Ok(())
}

/// Uniquement dans le processus auxiliaire borné de `verifier`.
pub fn verifier_native(fichier: &Path, admis: &[String]) -> Result<(), String> {
    if admis.is_empty()
        || !admis
            .iter()
            .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("Liste de certificats d'éditeur absente ou invalide.".into());
    }
    super::fichiers::ordinaire(fichier, false)?;
    let chemin: Vec<u16> = fichier.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(chemin.as_ptr()),
        ..Default::default()
    };
    let mut donnees = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SÛRETÉ : structures, chemin et GUID valides jusqu'à la fermeture de l'état ci-dessous.
    let resultat =
        unsafe { WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut donnees).cast()) };
    let verification = if resultat != 0 {
        Err(format!(
            "Vérification de confiance Windows : code {resultat:#x}."
        ))
    } else {
        // SÛRETÉ : l'état WinVerifyTrust réussi possède toute la chaîne jusqu'à CLOSE.
        unsafe {
            let fournisseur = WTHelperProvDataFromStateData(donnees.hWVTStateData);
            let signataire = if fournisseur.is_null() {
                std::ptr::null_mut()
            } else {
                WTHelperGetProvSignerFromChain(fournisseur, 0, false, 0)
            };
            let certificat = if signataire.is_null() {
                std::ptr::null_mut()
            } else {
                WTHelperGetProvCertFromChain(signataire, 0)
            };
            if certificat.is_null() || (*certificat).pCert.is_null() {
                Err("Certificat d'éditeur absent de la signature vérifiée.".into())
            } else {
                let c = &*(*certificat).pCert;
                if c.pbCertEncoded.is_null()
                    || c.cbCertEncoded == 0
                    || c.cbCertEncoded > 1024 * 1024
                {
                    Err("Certificat d'éditeur invalide.".into())
                } else {
                    let der = std::slice::from_raw_parts(c.pbCertEncoded, c.cbCertEncoded as usize);
                    let empreinte: String =
                        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der)
                            .as_ref()
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                    editeur_admis(&empreinte, admis)
                }
            }
        }
    };
    donnees.dwStateAction = WTD_STATEACTION_CLOSE;
    // SÛRETÉ : ferme exactement l'état ouvert ci-dessus, même après un refus.
    let fermeture =
        unsafe { WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut donnees).cast()) };
    verification?;
    if fermeture != 0 {
        return Err(format!(
            "Fermeture de la vérification : code {fermeture:#x}."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editeur_non_configure_refuse() {
        let a = "ab".repeat(32);
        assert!(editeur_admis(&a, &[]).is_err());
        assert!(editeur_admis(&a, &["cd".repeat(32)]).is_err());
        assert!(editeur_admis(&a, &[a.to_uppercase()]).is_ok());
        assert!(editeur_admis("ab", &["ab".into()]).is_err());
    }
}
