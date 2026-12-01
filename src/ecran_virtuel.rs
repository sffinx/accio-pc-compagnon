//! Écran virtuel d'Accio PC : le pilote `pilote/ecran-virtuel` (IddCx, mode utilisateur, dérivé
//! de Virtual Display Driver sous licence MIT).
//!
//! - Installation : périphérique racine `Root\AccioVDD` créé par SetupAPI, puis pilote posé
//!   dessus. Retrait : périphérique supprimé et paquet retiré du magasin de pilotes.
//! - Réglages : `vdd_settings.xml` dans le dossier indiqué par
//!   `HKLM\SOFTWARE\Accio PC\EcranVirtuel\VDDPATH` (écriture réservée au système et aux
//!   administrateurs ; le pilote, qui tourne sous LocalService, peut y écrire le nombre d'écrans).
//! - Commandes : tube `\\.\pipe\AccioPCEcranVirtuel`, ouvert au système et aux administrateurs
//!   seulement, jamais par le réseau. `RELOAD_DRIVER` relit les réglages.
//! - Afficher, masquer : le pilote affiche toujours au moins un écran (il remplace 0 par 1). Hors
//!   session, le périphérique est donc **désactivé** ; afficher l'active, puis impose le mode de
//!   l'appareil (Windows garde sinon la définition qu'il avait retenue pour cet écran). Imposer le
//!   mode se fait dans la session ouverte : le moteur lance ces commandes dans la session, comme
//!   ses commandes de préparation, et non le service en session 0.

use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DICD_GENERATE_ID, DICS_FLAG_GLOBAL, DIF_REGISTERDEVICE, DIF_REMOVE, DIGCF_PRESENT, DIREG_DRV,
    GUID_DEVCLASS_DISPLAY, HDEVINFO, INSTALLFLAG_FORCE, SP_DEVINFO_DATA, SPDRP_HARDWAREID,
    SUOI_FORCEDELETE, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList,
    SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
    SetupDiSetDeviceRegistryPropertyW, SetupUninstallOEMInfW, UpdateDriverForPlugAndPlayDevicesW,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    WriteFile,
};
use windows::Win32::System::Pipes::{
    PIPE_READMODE_MESSAGE, SetNamedPipeHandleState, WaitNamedPipeW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{BOOL, PCWSTR, w};

use std::time::{Duration, Instant};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DISABLE_UI_NOT_OK, CM_Disable_DevNode, CM_Enable_DevNode, CR_SUCCESS,
};
use windows::Win32::Graphics::Gdi::{
    CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
    DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
};
use windows::Win32::System::Registry::RegDeleteKeyW;

/// Identifiant matériel du périphérique (celui de l'INF)
pub const ID_MATERIEL: &str = "Root\\AccioVDD";
const TUBE: PCWSTR = w!("\\\\.\\pipe\\AccioPCEcranVirtuel");
const CLE_REGISTRE: PCWSTR = w!("SOFTWARE\\Accio PC\\EcranVirtuel");
const CLE_PARENTE: PCWSTR = w!("SOFTWARE\\Accio PC");

/// Dossier des réglages (ACL protégée : système et administrateurs, LocalService en écriture
/// pour le pilote) et sa déclaration dans le registre
pub fn preparer(dossier: &Path) -> Result<(), String> {
    if let Some(parent) = dossier.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{} : {e}", parent.display()))?;
    }
    if !dossier.exists() {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: SDDL constante ; descripteur libéré par LocalFree ci-dessous.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;LS)"),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|e| format!("droits du dossier : {e}"))?;
        let attributs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let chemin = large(&dossier.to_string_lossy());
        // SAFETY: chemin terminé par un zéro, attributs valides pendant l'appel.
        let cree = unsafe { CreateDirectoryW(PCWSTR(chemin.as_ptr()), Some(&attributs)) };
        // SAFETY: descripteur alloué par ConvertString…, libéré une fois.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        cree.map_err(|e| format!("{} : {e}", dossier.display()))?;
    }
    let mut cle = HKEY::default();
    // SAFETY: chemin constant ; clé fermée ci-dessous.
    let ouverte = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            CLE_REGISTRE,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut cle,
            None,
        )
    };
    if ouverte.is_err() {
        return Err(format!(
            "registre (droits d'administrateur ?) : {}",
            windows::core::Error::from_hresult(ouverte.to_hresult())
        ));
    }
    let valeur = large(&dossier.to_string_lossy());
    // SAFETY: clé ouverte ; données REG_SZ terminées par un zéro.
    let ecrit = unsafe { RegSetValueExW(cle, w!("VDDPATH"), None, REG_SZ, Some(octets(&valeur))) };
    // SAFETY: clé ouverte ci-dessus.
    let _ = unsafe { RegCloseKey(cle) };
    if ecrit.is_err() {
        return Err(format!(
            "registre : {}",
            windows::core::Error::from_hresult(ecrit.to_hresult())
        ));
    }
    Ok(())
}

/// Retire la déclaration du registre et le dossier des réglages
pub fn nettoyer(dossier: &Path) -> Result<(), String> {
    // SAFETY: chemin constant.
    let r = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, CLE_REGISTRE) };
    if r.is_err() && r != ERROR_FILE_NOT_FOUND {
        return Err(format!(
            "registre : {}",
            windows::core::Error::from_hresult(r.to_hresult())
        ));
    }
    // La clé « Accio PC » part aussi si elle est vide (Windows refuse sinon : elle reste)
    // SAFETY: chemin constant.
    let _ = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, CLE_PARENTE) };
    match std::fs::remove_dir_all(dossier) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{} : {e}", dossier.display())),
    }
    // Idem pour le dossier « Accio PC » de ProgramData : supprimé seulement s'il est vide
    if let Some(parent) = dossier.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// Active ou désactive chaque périphérique `Root\AccioVDD` (désactivé : aucun écran virtuel)
pub fn activer(actif: bool) -> Result<usize, String> {
    let noeuds = noeuds()?;
    for &noeud in &noeuds {
        // SAFETY: nœud de périphérique valide, lu à l'instant.
        let r = unsafe {
            if actif {
                CM_Enable_DevNode(noeud, 0)
            } else {
                CM_Disable_DevNode(noeud, CM_DISABLE_UI_NOT_OK)
            }
        };
        if r != CR_SUCCESS {
            let action = if actif {
                "activation"
            } else {
                "désactivation"
            };
            return Err(format!("{action} du périphérique : code {}", r.0));
        }
    }
    Ok(noeuds.len())
}

/// Affiche l'écran virtuel à ce mode : réglages, activation (ou rechargement s'il l'était déjà),
/// puis mode imposé dès que Windows a branché l'écran (5 s au plus)
pub fn afficher(
    dossier: &Path,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
    journal: bool,
) -> Result<String, String> {
    ecrire_reglages(dossier, 1, largeur, hauteur, frequence, journal)?;
    if ecran_branche().is_some() {
        commande("RELOAD_DRIVER")?;
    } else if activer(true)? == 0 {
        return Err("pilote d'écran virtuel non installé".into());
    }
    let debut = Instant::now();
    let nom = loop {
        if let Some(nom) = ecran_branche() {
            break nom;
        }
        if debut.elapsed() > Duration::from_secs(5) {
            return Err("l'écran virtuel n'est pas apparu en 5 s".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        dmPelsWidth: largeur,
        dmPelsHeight: hauteur,
        dmDisplayFrequency: frequence,
        ..Default::default()
    };
    let nom_w = large(&nom);
    // Juste après le branchement, Windows peut encore régler l'écran : quelques essais
    let mut dernier = DISP_CHANGE(0);
    for _ in 0..20 {
        // SAFETY: nom de l'écran terminé par un zéro ; mode à la bonne taille.
        dernier = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(nom_w.as_ptr()),
                Some(&raw mut mode),
                None,
                CDS_UPDATEREGISTRY,
                None,
            )
        };
        if dernier == DISP_CHANGE_SUCCESSFUL {
            // Preuve : le mode que Windows applique vraiment à cet écran, relu à l'instant
            let mut lu = DEVMODEW {
                dmSize: size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: nom terminé par un zéro ; structure à la taille annoncée.
            let ok = unsafe {
                EnumDisplaySettingsW(PCWSTR(nom_w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut lu)
            }
            .as_bool();
            if !ok {
                return Err(format!("mode de {nom} illisible après réglage"));
            }
            if (lu.dmPelsWidth, lu.dmPelsHeight, lu.dmDisplayFrequency)
                != (largeur, hauteur, frequence)
            {
                return Err(format!(
                    "{nom} est en {} × {} à {} Hz au lieu de {largeur} × {hauteur} à {frequence} Hz",
                    lu.dmPelsWidth, lu.dmPelsHeight, lu.dmDisplayFrequency
                ));
            }
            return Ok(format!(
                "{nom}, {} × {} à {} Hz",
                lu.dmPelsWidth, lu.dmPelsHeight, lu.dmDisplayFrequency
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(format!(
        "mode {largeur} × {hauteur} à {frequence} Hz refusé par Windows (code {})",
        dernier.0
    ))
}

/// Nom système (`\\.\DISPLAYn`) de l'écran virtuel s'il est branché au bureau
fn ecran_branche() -> Option<String> {
    let texte = |t: &[u16]| {
        String::from_utf16_lossy(&t[..t.iter().position(|&c| c == 0).unwrap_or(t.len())])
    };
    for i in 0.. {
        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: structure à la taille annoncée, remplie par le système.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0) }.as_bool() {
            return None;
        }
        // Windows donne à l'adaptateur d'un écran IddCx l'identifiant matériel de son pilote
        // (constaté : `Root\SudoMaker\SudoVDA`, `Root\Parsec\VDA`) : stable, indépendant de la langue
        if (dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP).0 != 0
            && texte(&dd.DeviceID).eq_ignore_ascii_case(ID_MATERIEL)
        {
            return Some(texte(&dd.DeviceName));
        }
    }
    None
}

/// Adaptateurs et écrans tels que Windows les rapporte (diagnostic) : nom, description,
/// identifiant, branché ou non
pub fn lister() -> Vec<String> {
    let texte = |t: &[u16]| {
        String::from_utf16_lossy(&t[..t.iter().position(|&c| c == 0).unwrap_or(t.len())])
    };
    let mut lignes = Vec::new();
    for i in 0.. {
        let mut a = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: structure à la taille annoncée, remplie par le système.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut a, 0) }.as_bool() {
            break;
        }
        let branche = (a.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP).0 != 0;
        lignes.push(format!(
            "{} | {} | {} | {}",
            texte(&a.DeviceName),
            texte(&a.DeviceString),
            texte(&a.DeviceID),
            if branche { "branché" } else { "non branché" }
        ));
        let nom = a.DeviceName;
        for j in 0.. {
            let mut m = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: nom d'adaptateur terminé par un zéro (tableau de Windows), structure locale.
            if !unsafe { EnumDisplayDevicesW(PCWSTR(nom.as_ptr()), j, &mut m, 0) }.as_bool() {
                break;
            }
            lignes.push(format!(
                "    écran : {} | {}",
                texte(&m.DeviceString),
                texte(&m.DeviceID)
            ));
        }
    }
    lignes
}

/// Nœuds (DEVINST) des périphériques `Root\AccioVDD` présents
fn noeuds() -> Result<Vec<u32>, String> {
    // SAFETY: liste des périphériques présents de la classe Affichage.
    let liste = Liste(
        unsafe {
            SetupDiGetClassDevsW(
                Some(&GUID_DEVCLASS_DISPLAY),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT,
            )
        }
        .map_err(|e| e.to_string())?,
    );
    let mut trouves = Vec::new();
    for i in 0.. {
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: index lu jusqu'à l'échec (fin de liste).
        if unsafe { SetupDiEnumDeviceInfo(liste.0, i, &mut info) }.is_err() {
            break;
        }
        if identifiants(liste.0, &info)
            .iter()
            .any(|id| id.eq_ignore_ascii_case(ID_MATERIEL))
        {
            trouves.push(info.DevInst);
        }
    }
    Ok(trouves)
}

/// Crée le périphérique racine et y installe le pilote de `inf`. Vrai : redémarrage demandé
/// par Windows (rare pour un pilote en mode utilisateur).
pub fn installer(inf: &Path) -> Result<bool, String> {
    let id = multi_sz(ID_MATERIEL);
    // SAFETY: liste de périphériques de la classe Affichage, détruite par `Liste`.
    let liste = Liste(
        unsafe { SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), None) }
            .map_err(|e| e.to_string())?,
    );
    let mut info = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    // SAFETY: chaînes constantes ; `info` rempli par l'appel.
    unsafe {
        SetupDiCreateDeviceInfoW(
            liste.0,
            w!("Display"),
            &GUID_DEVCLASS_DISPLAY,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut info),
        )
        .map_err(|e| format!("création du périphérique : {e}"))?;
        SetupDiSetDeviceRegistryPropertyW(liste.0, &mut info, SPDRP_HARDWAREID, Some(octets(&id)))
            .map_err(|e| format!("identifiant matériel : {e}"))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, liste.0, Some(&info))
            .map_err(|e| format!("enregistrement du périphérique : {e}"))?;
    }
    let chemin = large(&inf.to_string_lossy());
    let mut redemarrer = BOOL(0);
    // SAFETY: identifiant et chemin terminés par un zéro.
    let pose = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            PCWSTR(id.as_ptr()),
            PCWSTR(chemin.as_ptr()),
            INSTALLFLAG_FORCE,
            Some(&mut redemarrer),
        )
    };
    if let Err(e) = pose {
        // Pas de périphérique fantôme sans pilote
        // SAFETY: périphérique enregistré ci-dessus.
        let _ = unsafe { SetupDiCallClassInstaller(DIF_REMOVE, liste.0, Some(&info)) };
        return Err(format!("installation du pilote : {e}"));
    }
    Ok(redemarrer.as_bool())
}

/// Supprime chaque périphérique `Root\AccioVDD` et retire son paquet du magasin de pilotes
pub fn retirer() -> Result<usize, String> {
    // SAFETY: liste des périphériques présents de la classe Affichage.
    let liste = Liste(
        unsafe {
            SetupDiGetClassDevsW(
                Some(&GUID_DEVCLASS_DISPLAY),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT,
            )
        }
        .map_err(|e| e.to_string())?,
    );
    let mut paquets: Vec<String> = Vec::new();
    let mut retires = 0;
    for i in 0.. {
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: index lu jusqu'à l'échec (fin de liste).
        if unsafe { SetupDiEnumDeviceInfo(liste.0, i, &mut info) }.is_err() {
            break;
        }
        if !identifiants(liste.0, &info)
            .iter()
            .any(|id| id.eq_ignore_ascii_case(ID_MATERIEL))
        {
            continue;
        }
        if let Some(inf) = inf_publie(liste.0, &info)
            && !paquets.contains(&inf)
        {
            paquets.push(inf);
        }
        // SAFETY: périphérique de la liste.
        unsafe { SetupDiCallClassInstaller(DIF_REMOVE, liste.0, Some(&info)) }
            .map_err(|e| format!("suppression du périphérique : {e}"))?;
        retires += 1;
    }
    for inf in paquets {
        let nom = large(&inf);
        // SAFETY: nom du paquet publié (oemNN.inf), terminé par un zéro.
        if !unsafe { SetupUninstallOEMInfW(PCWSTR(nom.as_ptr()), SUOI_FORCEDELETE, None) }.as_bool()
        {
            return Err(format!(
                "retrait du paquet {inf} : {}",
                windows::core::Error::from_thread()
            ));
        }
    }
    Ok(retires)
}

/// Écrit les réglages du pilote : un mode unique (celui de l'appareil), `ecrans` écrans.
/// `journal` : journal détaillé du pilote dans `<dossier>\Logs`, lu au chargement du pilote
/// (diagnostic seulement : il grossit vite). Écriture dans un fichier temporaire puis
/// renommage : jamais de fichier à moitié écrit.
pub fn ecrire_reglages(
    dossier: &Path,
    ecrans: u32,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
    journal: bool,
) -> Result<(), String> {
    let mut xml = String::from("<?xml version='1.0' encoding='utf-8'?>\n<vdd_settings>\n");
    let _ = write!(
        xml,
        "    <monitors>\n        <count>{ecrans}</count>\n    </monitors>\n"
    );
    xml.push_str("    <gpu>\n        <friendlyname>default</friendlyname>\n    </gpu>\n");
    let _ = write!(
        xml,
        "    <global>\n        <g_refresh_rate>{frequence}</g_refresh_rate>\n    </global>\n"
    );
    let _ = write!(
        xml,
        "    <resolutions>\n        <resolution>\n            <width>{largeur}</width>\n            <height>{hauteur}</height>\n            <refresh_rate>{frequence}</refresh_rate>\n        </resolution>\n    </resolutions>\n"
    );
    let _ = write!(
        xml,
        "    <options>\n        <CustomEdid>false</CustomEdid>\n        <PreventSpoof>false</PreventSpoof>\n        <EdidCeaOverride>false</EdidCeaOverride>\n        <HardwareCursor>true</HardwareCursor>\n        <SDR10bit>false</SDR10bit>\n        <HDRPlus>false</HDRPlus>\n        <logging>{journal}</logging>\n        <debuglogging>{journal}</debuglogging>\n    </options>\n</vdd_settings>\n"
    );
    let fichier = dossier.join("vdd_settings.xml");
    let temporaire = dossier.join("vdd_settings.xml.tmp");
    std::fs::write(&temporaire, xml).map_err(|e| format!("{} : {e}", temporaire.display()))?;
    std::fs::rename(&temporaire, &fichier).map_err(|e| format!("{} : {e}", fichier.display()))
}

/// Envoie une commande au pilote (UTF-16, mode message)
pub fn commande(texte: &str) -> Result<(), String> {
    // SAFETY: nom constant terminé par un zéro.
    if !unsafe { WaitNamedPipeW(TUBE, 3000) }.as_bool() {
        return Err("le pilote d'écran virtuel ne répond pas".into());
    }
    // SAFETY: nom constant ; handle fermé ci-dessous.
    let tube = unsafe {
        CreateFileW(
            TUBE,
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("tube du pilote : {e}"))?;
    let message: Vec<u8> = texte
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    // SAFETY: handle valide ; tampon vivant pendant l'appel.
    let resultat = unsafe {
        SetNamedPipeHandleState(tube, Some(&PIPE_READMODE_MESSAGE), None, None)
            .and_then(|()| WriteFile(tube, Some(&message), None, None))
    };
    // SAFETY: handle ouvert ci-dessus.
    let _ = unsafe { CloseHandle(tube) };
    resultat.map_err(|e| format!("commande « {texte} » : {e}"))
}

/// Liste SetupAPI détruite en fin de portée
struct Liste(HDEVINFO);

impl Drop for Liste {
    fn drop(&mut self) {
        // SAFETY: liste obtenue d'une fonction SetupDi, détruite une seule fois.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn identifiants(liste: HDEVINFO, info: &SP_DEVINFO_DATA) -> Vec<String> {
    let mut tampon = vec![0u8; 1024];
    let mut taille = 0u32;
    // SAFETY: tampon et taille locaux.
    if unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            liste,
            info,
            SPDRP_HARDWAREID,
            None,
            Some(&mut tampon),
            Some(&mut taille),
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    let mots: Vec<u16> = tampon[..taille as usize]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    mots.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// Nom du paquet publié (`oemNN.inf`) du pilote d'un périphérique, lu dans sa clé de pilote
fn inf_publie(liste: HDEVINFO, info: &SP_DEVINFO_DATA) -> Option<String> {
    // SAFETY: clé de pilote du périphérique, fermée ci-dessous.
    let cle =
        unsafe { SetupDiOpenDevRegKey(liste, info, DICS_FLAG_GLOBAL.0, 0, DIREG_DRV, KEY_READ.0) }
            .ok()?;
    let mut tampon = [0u16; 260];
    let mut taille = size_of_val(&tampon) as u32;
    // SAFETY: tampon local de la taille annoncée.
    let lu = unsafe {
        RegQueryValueExW(
            cle,
            w!("InfPath"),
            None,
            None,
            Some(tampon.as_mut_ptr().cast()),
            Some(&mut taille),
        )
    };
    // SAFETY: clé ouverte ci-dessus.
    let _ = unsafe { RegCloseKey(cle) };
    if lu.is_err() {
        return None;
    }
    let fin = tampon.iter().position(|&c| c == 0).unwrap_or(tampon.len());
    Some(String::from_utf16_lossy(&tampon[..fin]))
}

fn large(texte: &str) -> Vec<u16> {
    texte.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Liste de chaînes terminée par deux zéros (REG_MULTI_SZ)
fn multi_sz(texte: &str) -> Vec<u16> {
    texte.encode_utf16().chain([0, 0]).collect()
}

fn octets(mots: &[u16]) -> &[u8] {
    // SAFETY: vue en octets d'un tableau de u16 contigu (alignement de u8 = 1).
    unsafe { std::slice::from_raw_parts(mots.as_ptr().cast::<u8>(), size_of_val(mots)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reglages_un_seul_mode() {
        let dossier = std::env::temp_dir().join(format!("accio-vdd-{}", std::process::id()));
        std::fs::create_dir_all(&dossier).expect("dossier");
        ecrire_reglages(&dossier, 1, 2796, 1290, 120, false).expect("écriture");
        let xml = std::fs::read_to_string(dossier.join("vdd_settings.xml")).expect("lecture");
        assert!(xml.contains("<count>1</count>"));
        assert!(xml.contains("<logging>false</logging>"));
        assert!(xml.contains("<width>2796</width>") && xml.contains("<height>1290</height>"));
        assert_eq!(xml.matches("<resolution>").count(), 1);
        assert!(!dossier.join("vdd_settings.xml.tmp").exists());
        let _ = std::fs::remove_dir_all(&dossier);
    }

    #[test]
    fn liste_de_chaines_terminee_par_deux_zeros() {
        let m = multi_sz("Root\\AccioVDD");
        assert_eq!(&m[m.len() - 2..], &[0, 0]);
        assert_eq!(octets(&m).len(), m.len() * 2);
    }
}
