//! Consultation en lecture seule par le service. Le compte standard ne peut pas
//! interroger CiTool. Aucune commande de modification n’est acceptée sur le tube.
use std::ffi::OsStr;
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::core::w;

const ID: &str = "CC854D44-FDBC-46B4-8A54-84A3D42940A1";

fn recu() -> Result<Option<String>, String> {
    let mut valeur = [0u16; 65];
    let mut taille = size_of_val(&valeur) as u32;
    // Sûreté : identifiants fixes, type et taille bornés à une seule empreinte.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Sffinx\Accio PC\Politique"),
            w!("SHA256"),
            RRF_RT_REG_SZ,
            None,
            Some(valeur.as_mut_ptr().cast()),
            Some(&mut taille),
        )
    };
    if matches!(r, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
        return Ok(None);
    }
    r.ok()
        .map_err(|e| format!("Lecture du reçu de politique : {e}"))?;
    if taille as usize != size_of_val(&valeur) || valeur[64] != 0 {
        return Err("Taille du reçu de politique incorrecte.".into());
    }
    let texte = String::from_utf16(&valeur[..64]).map_err(|_| "Reçu de politique illisible.")?;
    if !texte.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Reçu de politique incorrect.".into());
    }
    Ok(Some(texte))
}

/// État déclaré par Windows, sans modifier la politique du système.
pub fn mode_sac() -> Option<u32> {
    let mut mode = 0u32;
    let mut taille = size_of_val(&mode) as u32;
    // Sûreté : lecture d’un entier système de quatre octets uniquement.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\CI\Policy"),
            w!("VerifiedAndReputablePolicyState"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut mode).cast()),
            Some(&mut taille),
        )
    };
    (r.is_ok() && mode <= 2).then_some(mode)
}

fn analyser(sortie: &[u8]) -> Result<Option<bool>, String> {
    let liste: serde_json::Value =
        serde_json::from_slice(sortie).map_err(|_| "Réponse de CiTool illisible.")?;
    let mut trouve = None;
    for politique in liste["Policies"]
        .as_array()
        .ok_or("Liste de politiques absente.")?
    {
        let identifiant = politique["PolicyID"]
            .as_str()
            .ok_or("Identifiant de politique absent.")?;
        let guid = identifiant
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(identifiant);
        if !guid.eq_ignore_ascii_case(ID) {
            continue;
        }
        if trouve.is_some() {
            return Err("Politique ambiguë.".into());
        }
        trouve = Some(
            politique["IsEnforced"] == true
                && politique["IsOnDisk"] == true
                && politique["IsAuthorized"] == true
                && politique["IsSystemPolicy"] == false,
        );
    }
    Ok(trouve)
}

pub(crate) fn consulter() -> Result<Option<bool>, String> {
    let systeme = super::dossiers::windows()?.join("System32");
    let outil = systeme.join("CiTool.exe");
    if !super::socle::existe(&outil)? {
        return Ok(None);
    }
    let chemin = systeme
        .join("CodeIntegrity/CiPolicies/Active")
        .join(format!("{{{ID}}}.cip"));
    let attendu = recu()?;
    if attendu.is_none() && mode_sac() != Some(2) {
        return Ok(None);
    }
    let sortie = crate::processus::executer(
        &outil,
        &[OsStr::new("-lp"), OsStr::new("-json")],
        Duration::from_secs(10),
    )?;
    if sortie.code != 0 {
        return Err(format!(
            "Consultation de CiTool refusée, code {}.",
            sortie.code
        ));
    }
    match (
        analyser(&sortie.stdout)?,
        attendu,
        super::socle::existe(&chemin)?,
    ) {
        (None, None, false) => Ok(Some(false)),
        (Some(true), Some(sha), true) => {
            super::fichiers::ordinaire(&chemin, false)?;
            let octets = crate::mises_a_jour::lire_borne(&chemin, 16 * 1024 * 1024)?;
            let h = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &octets);
            let empreinte: String = h.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            Ok(empreinte.eq_ignore_ascii_case(&sha).then_some(true))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn une_politique_listee_ne_suffit_pas() {
        let actif = json!({"PolicyID":format!("{{{ID}}}"),"IsEnforced":true,"IsAuthorized":true,"IsOnDisk":true,"IsSystemPolicy":false});
        let lire = |p| analyser(&serde_json::to_vec(&json!({"Policies":p})).expect("json"));
        assert_eq!(lire(json!([actif])), Ok(Some(true)));
        for cle in ["IsEnforced", "IsAuthorized", "IsOnDisk", "IsSystemPolicy"] {
            let mut incoherent = actif.clone();
            incoherent[cle] = json!(cle == "IsSystemPolicy");
            assert_eq!(lire(json!([incoherent])), Ok(Some(false)));
        }
        assert_eq!(lire(json!([])), Ok(None));
        assert!(lire(json!([actif, actif])).is_err());
        assert!(analyser(b"{}").is_err());
    }
}
