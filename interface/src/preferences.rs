//! Préférences locales du bureau. Les choix de diffusion restent côté service.
use crate::contrat::{Apparence, Reglages};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, w};

const CLE: &str = r"Software\Sffinx\Accio PC\Bureau";
const DEMARRAGE: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RETRAIT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sffinx.AccioPC";

pub fn lire(r: &mut Reglages) {
    use crate::systeme::registre_dword;
    r.apparence = match registre_dword(CLE, "Apparence") {
        Some(1) => Apparence::Sombre,
        Some(2) => Apparence::Clair,
        _ => Apparence::Systeme,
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

pub fn politique(choix: bool) -> Result<(), String> {
    accio_pc::installation_windows::appli::politique_depuis_bureau(&recu_maintenance()?, choix)
}

// Aucune inscription si on lance une copie de développement ou un aperçu.
pub fn demarrage(actif: bool) -> Result<(), String> {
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
    let attendu = format!(
        "\"{}\" --notification",
        exe.to_str().ok_or("Chemin illisible.")?
    );
    let existant = valeur(DEMARRAGE, "Sffinx.AccioPC")?;
    if existant.as_ref().is_some_and(|s| s != &attendu) {
        return Err("Une autre entrée de démarrage existe.".into());
    }
    if actif == existant.is_some() {
        return Ok(());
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
    .map_err(|e| format!("Démarrage automatique : {e}"))
}
