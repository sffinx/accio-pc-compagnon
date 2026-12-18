//! Démarrer ouvre la fenêtre du compte, sans l’option de démarrage en arrière-plan.
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use windows::Win32::Storage::FileSystem::MoveFileW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{FOLDERID_Programs, IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{HSTRING, Interface};

const DESCRIPTION: &str = "Ouvrir Accio PC";

pub(super) fn menu(bureau: &Path, installer: bool) -> Result<(), String> {
    let dossier = super::super::dossiers::connu(&FOLDERID_Programs)?;
    gerer(&dossier, bureau, installer).map_err(|e| format!("Raccourci du menu Démarrer : {e}"))
}

fn gerer(dossier: &Path, bureau: &Path, installer: bool) -> Result<(), String> {
    let chemin = dossier.join("Accio PC.lnk");
    let existe = chemin.try_exists().map_err(|e| e.to_string())?;
    if existe == installer {
        return Ok(());
    }
    // SÛRETÉ : chaque initialisation réussie est équilibrée sur ce fil après
    // libération des interfaces. Aucune élévation ni résolution de cible.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let resultat = modifier(&chemin, bureau, installer);
    unsafe { CoUninitialize() };
    resultat
}

fn modifier(chemin: &Path, bureau: &Path, installer: bool) -> Result<(), String> {
    let nom = HSTRING::from(chemin.as_os_str());
    // SÛRETÉ : COM est initialisé sur ce fil. Les chaînes et tampons restent
    // valides pendant les appels. GetPath accepte une structure de recherche nulle.
    unsafe {
        let lien: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let fichier: IPersistFile = lien.cast().map_err(|e| e.to_string())?;
        if !installer {
            super::super::fichiers::ordinaire(chemin, false)?;
            let mut cible = vec![0u16; 32768];
            let mut arguments = [0u16; 256];
            let mut description = [0u16; 256];
            // Un lien remplacé, personnalisé ou illisible ne nous appartient plus.
            if fichier
                .Load(&nom, STGM_READ)
                .and_then(|_| lien.GetPath(&mut cible, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32))
                .and_then(|_| lien.GetArguments(&mut arguments))
                .and_then(|_| lien.GetDescription(&mut description))
                .is_err()
                || arguments[0] != 0
                || texte(&description) != DESCRIPTION
                || texte(&cible) != bureau
            {
                return Ok(());
            }
            return fs::remove_file(chemin).map_err(|e| e.to_string());
        }
        let exe = HSTRING::from(bureau.as_os_str());
        let dossier = bureau.parent().ok_or("Emplacement du bureau inconnu.")?;
        lien.SetPath(&exe)
            .and_then(|_| lien.SetWorkingDirectory(&HSTRING::from(dossier.as_os_str())))
            .and_then(|_| lien.SetDescription(&HSTRING::from(DESCRIPTION)))
            .and_then(|_| lien.SetIconLocation(&exe, 0))
            .map_err(|e| e.to_string())?;
        // MoveFileW refuse de remplacer un fichier apparu pendant la création.
        let temporaire = chemin.with_extension(format!("{}.tmp", std::process::id()));
        fs::File::create_new(&temporaire).map_err(|e| e.to_string())?;
        let tmp = HSTRING::from(temporaire.as_os_str());
        if let Err(e) = fichier
            .Save(&tmp, false)
            .and_then(|_| MoveFileW(&tmp, &nom))
        {
            fs::remove_file(&temporaire).map_err(|r| format!("{e}. Nettoyage : {r}"))?;
            return Err(e.to_string());
        }
    }
    Ok(())
}

fn texte(tampon: &[u16]) -> std::ffi::OsString {
    let n = tampon.iter().position(|v| *v == 0).unwrap_or(tampon.len());
    std::ffi::OsString::from_wide(&tampon[..n])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demarrer_sans_argument_et_retrait_limite_a_notre_lien() -> Result<(), String> {
        let dossier = std::env::temp_dir().join(format!("accio-menu-{}", std::process::id()));
        fs::create_dir(&dossier).map_err(|e| e.to_string())?;
        let bureau = std::env::current_exe().map_err(|e| e.to_string())?;
        let chemin = dossier.join("Accio PC.lnk");
        gerer(&dossier, &bureau, true)?;
        let original = fs::read(&chemin).map_err(|e| e.to_string())?;
        gerer(&dossier, &bureau, true)?;
        gerer(&dossier, &dossier.join("autre.exe"), false)?;
        assert_eq!(fs::read(&chemin).map_err(|e| e.to_string())?, original);
        gerer(&dossier, &bureau, false)?;
        assert!(!chemin.exists());
        gerer(&dossier, &bureau, false)?;
        fs::write(&chemin, b"tiers").map_err(|e| e.to_string())?;
        gerer(&dossier, &bureau, true)?;
        gerer(&dossier, &bureau, false)?;
        assert_eq!(fs::read(&chemin).map_err(|e| e.to_string())?, b"tiers");
        fs::remove_file(chemin).map_err(|e| e.to_string())?;
        fs::remove_dir(dossier).map_err(|e| e.to_string())
    }
}
