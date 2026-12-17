//! Préférences locales du bureau. Les choix de diffusion restent côté service.
use crate::contrat::{Apparence, Reglages};
use accio_pc::mises_a_jour::Version;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, w};

const CLE: &str = r"Software\Sffinx\Accio PC\Bureau";
const DEMARRAGE: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RETRAIT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sffinx.AccioPC";

pub fn lire(r: &mut Reglages) {
    use crate::systeme::registre_dword;
    r.apparence = match registre_dword(CLE, "Apparence") {
        Some(0) => Apparence::Systeme,
        Some(2) => Apparence::Clair,
        _ => Apparence::Sombre,
    };
    r.icone_notification = registre_dword(CLE, "Icone") != Some(0);
}

pub fn enregistrer(nom: &str, valeur: u32) -> Result<(), String> {
    // SÛRETÉ : valeur DWORD et noms UTF-16 gardés pendant l’appel.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(CLE),
            &HSTRING::from(nom),
            REG_DWORD.0,
            Some((&valeur as *const u32).cast()),
            4,
        )
    }
    .ok()
    .map_err(|e| format!("Préférence inaccessible : {e}"))
}

fn valeur(cle: &str, nom: &str) -> Result<Option<String>, String> {
    let mut texte = vec![0u16; 32768];
    let mut taille = (texte.len() * 2) as u32;
    // SÛRETÉ : la taille est exprimée en octets, le type est restreint à REG_SZ.
    let resultat = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(cle),
            &HSTRING::from(nom),
            RRF_RT_REG_SZ,
            None,
            Some(texte.as_mut_ptr().cast()),
            Some(&mut taille),
        )
    };
    if matches!(resultat, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
        return Ok(None);
    }
    resultat
        .ok()
        .map_err(|e| format!("Lecture des préférences : {e}"))?;
    let chaine = texte
        .get(..taille as usize / 2)
        .and_then(|s| s.strip_suffix(&[0]))
        .ok_or("Valeur de registre incorrecte.")?;
    String::from_utf16(chaine)
        .map(Some)
        .map_err(|_| "Valeur de registre illisible.".into())
}

fn recu_maintenance() -> Result<String, String> {
    if valeur(RETRAIT, "Proprietaire")?.as_deref() != Some("Sffinx.AccioPC.1") {
        return Err("Installation introuvable.".into());
    }
    valeur(RETRAIT, "Empreinte")?.ok_or_else(|| "Reçu absent.".into())
}

pub fn maintenance(retrait: bool) -> Result<(), String> {
    accio_pc::installation_windows::appli::maintenance_depuis_bureau(&recu_maintenance()?, retrait)
}

pub(crate) fn assistant_en_cours() -> Result<bool, String> {
    // L’assistant inscrit ce marqueur avant l’élévation et l’efface après la copie du compte.
    Ok(valeur(r"Software\Sffinx\Accio PC\Assistant", "Paquet")?.is_some())
}

pub fn maintenance_disponible() -> bool {
    recu_maintenance().is_ok()
}

// La copie de maintenance reste celle de l’installation. Windows doit afficher
// la version du bureau signé, une fois la même séquence confirmée par le service.
pub(crate) fn actualiser_version(Version(a, b, c): Version) -> Result<(), String> {
    let version = format!("{a}.{b}.{c}");
    if valeur(RETRAIT, "DisplayVersion")?.as_deref() == Some(&version) {
        return Ok(());
    }
    recu_maintenance()?;
    let texte = HSTRING::from(version);
    // SÛRETÉ : clé existante du compte uniquement. La chaîne UTF-16 inclut le zéro final.
    unsafe {
        let mut cle = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RETRAIT),
            None,
            KEY_SET_VALUE,
            &mut cle,
        )
        .ok()
        .map_err(|e| format!("Ouverture du registre de maintenance : {e}"))?;
        let resultat = RegSetKeyValueW(
            cle,
            None,
            w!("DisplayVersion"),
            REG_SZ.0,
            Some(texte.as_ptr().cast()),
            ((texte.len() + 1) * 2) as u32,
        );
        let _ = RegCloseKey(cle);
        resultat
            .ok()
            .map_err(|e| format!("Version affichée par Windows : {e}"))
    }
}

pub fn politique(choix: bool) -> Result<(), String> {
    accio_pc::installation_windows::appli::politique_depuis_bureau(&recu_maintenance()?, choix)
}

// Aucune inscription si on lance une copie de développement ou un aperçu.
fn commande_demarrage() -> Result<String, String> {
    if valeur(RETRAIT, "Proprietaire")?.as_deref() != Some("Sffinx.AccioPC.1") {
        return Err("Installation requise.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let profil = std::env::var_os("LOCALAPPDATA").ok_or("Profil introuvable.")?;
    if exe
        != std::path::PathBuf::from(profil)
            .join(r"Accio PC - Application\Composants\accio-pc-bureau.exe")
    {
        return Err("Emplacement du bureau inconnu.".into());
    }
    Ok(format!(
        "\"{}\" --notification",
        exe.to_str().ok_or("Chemin illisible.")?
    ))
}

fn verifier_demarrage(attendu: &str, entree: Option<&str>) -> Result<bool, String> {
    match entree {
        None => Ok(false),
        Some(s) if s == attendu => Ok(true),
        Some(_) => Err("Une autre entrée de démarrage existe.".into()),
    }
}

fn lire_demarrage(attendu: &str) -> Result<bool, String> {
    verifier_demarrage(attendu, valeur(DEMARRAGE, "Sffinx.AccioPC")?.as_deref())
}

pub fn demarrage_actif() -> Result<bool, String> {
    lire_demarrage(&commande_demarrage()?)
}

/// Renvoie l’état réel du compte avant l’écriture pour pouvoir annuler la modification.
pub fn demarrage(actif: bool) -> Result<bool, String> {
    let attendu = commande_demarrage()?;
    let precedent = lire_demarrage(&attendu)?;
    if actif == precedent {
        return Ok(precedent);
    }
    let cle = HSTRING::from(DEMARRAGE);
    let texte = HSTRING::from(attendu.as_str());
    // SÛRETÉ : seule l’entrée nominative du profil est modifiée, zéro final compris.
    unsafe {
        if actif {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &cle,
                w!("Sffinx.AccioPC"),
                REG_SZ.0,
                Some(texte.as_ptr().cast()),
                ((texte.len() + 1) * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, &cle, w!("Sffinx.AccioPC"))
        }
    }
    .ok()
    .map_err(|e| format!("Démarrage automatique : {e}"))?;
    Ok(precedent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_demarrage_appartient_au_compte_et_a_sa_commande_exacte() {
        let attendu = r#""C:\Essai\Accio PC\bureau.exe" --notification"#;
        assert_eq!(verifier_demarrage(attendu, None), Ok(false));
        assert_eq!(verifier_demarrage(attendu, Some(attendu)), Ok(true));
        for commande in ["", "autre.exe", r#""C:\Essai\Accio PC\bureau.exe""#] {
            assert!(verifier_demarrage(attendu, Some(commande)).is_err());
        }
    }
}
