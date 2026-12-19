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
//! - Modes de l'écran du PC pendant une session (Éteint, Côte à côte, Tel quel) : voir
//!   `debut_session` et `ecran_session`.

use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_PROB, CM_PROB_DISABLED, DN_HAS_PROBLEM,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DICD_GENERATE_ID, DICS_FLAG_GLOBAL, DIF_REGISTERDEVICE, DIF_REMOVE, DIGCF_PRESENT, DIREG_DRV,
    GUID_DEVCLASS_DISPLAY, HDEVINFO, INSTALLFLAG_FORCE, SP_DEVINFO_DATA, SPDRP_HARDWAREID,
    SUOI_FORCEDELETE, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList,
    SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
    SetupDiSetDeviceRegistryPropertyW, SetupUninstallOEMInfW, UpdateDriverForPlugAndPlayDevicesW,
};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_RATIONAL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig, SDC_ALLOW_CHANGES, SDC_APPLY,
    SDC_SAVE_TO_DATABASE, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_USE_SUPPLIED_DISPLAY_CONFIG,
    SDC_VALIDATE, SetDisplayConfig,
};

use crate::ecran_session::{EtatEcran, Mode};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, GENERIC_READ, GENERIC_WRITE,
    POINTL, WIN32_ERROR,
};

/// Retrait refusé par un programme (CR_REMOVE_VETOED)
const RETRAIT_REFUSE: u32 = 0x17;

/// Index de mode absent dans un chemin d'affichage (DISPLAYCONFIG_PATH_MODE_IDX_INVALID)
const MODE_ABSENT: u32 = 0xFFFF_FFFF;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING, WriteFile,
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
    CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE,
    DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW,
    DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
    ENUM_DISPLAY_SETTINGS_MODE, ENUM_REGISTRY_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
};
use windows::Win32::System::Registry::RegDeleteKeyW;

/// L'écran virtuel tourne au double du rythme de la session (`PUNKTFUNK_VDISPLAY_HZ_MULT`) :
/// une image qui rate de peu le rafraîchissement du bureau s'affiche quand même
pub const MULTIPLE_ECRAN_VIRTUEL: u32 = 2;
pub const MULTIPLE_ECRAN_VIRTUEL_TEXTE: &str = "2";
/// Fréquences d'origine des écrans du PC changées pour la session, rétablies à la fin
const FICHIER_FREQUENCES: &str = "frequences-avant.json";

/// Identifiant matériel du périphérique (celui de l'INF)
pub const ID_MATERIEL: &str = "Root\\AccioVDD";
const TUBE: PCWSTR = w!("\\\\.\\pipe\\AccioPCEcranVirtuel");
const CLE_REGISTRE: PCWSTR = w!("SOFTWARE\\Accio PC\\EcranVirtuel");
const CLE_PARENTE: PCWSTR = w!("SOFTWARE\\Accio PC");

/// Droits du dossier des réglages : système et administrateurs, LocalService (le pilote) en
/// écriture ; propriétaire Administrateurs
const DROITS_REGLAGES: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;LS)";

/// Dossier des réglages (et son parent `Accio PC`, voir `dossiers`) et sa déclaration dans le
/// registre
pub fn preparer(dossier: &Path) -> Result<(), String> {
    preparer_dossier(dossier)?;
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

/// Dossier des réglages (et son parent `Accio PC`), protégés (voir `dossiers`)
pub fn preparer_dossier(dossier: &Path) -> Result<(), String> {
    if let Some(parent) = dossier.parent() {
        crate::dossiers::proteger(parent, crate::dossiers::SYSTEME)?;
    }
    crate::dossiers::proteger(dossier, DROITS_REGLAGES)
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
    let (liste, mut peripheriques) = peripheriques_ecran()?;
    for info in &mut peripheriques {
        let noeud = info.DevInst;
        if actif && premiere_activation_requise(noeud)? {
            configurer_pilote_installe(liste.0, info)?;
            marquer_premiere_activation(noeud, false)?;
        }
        let debut = Instant::now();
        let mut retrait_reessaye = false;
        let r = loop {
            // SAFETY: nœud de périphérique valide, lu à l'instant.
            let r = unsafe {
                if actif {
                    CM_Enable_DevNode(noeud, 0)
                } else {
                    CM_Disable_DevNode(noeud, CM_DISABLE_UI_NOT_OK | windows::Win32::Devices::DeviceAndDriverInstallation::CM_DISABLE_PERSIST)
                }
            };
            // Retrait refusé par un programme qui tient encore l'écran (le moteur qui reprend
            // sa capture à la fin d'une session, constaté le 2026-12-03) : il le lâche vite
            // DWM peut consommer les cinq secondes dans le premier appel.
            // Respecter le veto, laisser le compositeur relâcher la sortie et
            // tenter au moins une fois le retrait normal, sans forcer le pilote.
            if actif
                || r.0 != RETRAIT_REFUSE
                || (retrait_reessaye && debut.elapsed() > Duration::from_secs(5))
            {
                break r;
            }
            retrait_reessaye = true;
            std::thread::sleep(Duration::from_millis(250));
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
    Ok(peripheriques.len())
}

/// Affiche l'écran virtuel à ce mode (voir `afficher_nom`) ; rend « \\.\DISPLAYn, L × H à F Hz »
pub fn afficher(
    dossier: &Path,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
    journal: bool,
) -> Result<String, String> {
    let nom = afficher_nom(dossier, largeur, hauteur, frequence, journal)?;
    Ok(format!("{nom}, {largeur} × {hauteur} à {frequence} Hz"))
}

/// Affiche l'écran virtuel à ce mode : réglages, activation (ou rechargement s'il l'était déjà),
/// puis mode imposé dès que Windows a branché l'écran (5 s au plus), et relu. Rend son nom
/// système (`\\.\DISPLAYn`).
fn afficher_nom(
    dossier: &Path,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
    journal: bool,
) -> Result<String, String> {
    ecrire_reglages(dossier, 1, largeur, hauteur, frequence, journal)?;
    let miroir_avant = miroir_actif();
    if ecran_branche().is_some() {
        commande("RELOAD_DRIVER")?;
    } else if activer(true)? == 0 {
        return Err("pilote d'écran virtuel non installé".into());
    }
    let debut = Instant::now();
    let mut etendu = false;
    let mut pause = Duration::from_micros(1_000_000 / 60);
    let nom = loop {
        if let Some(nom) = ecran_branche() {
            break nom;
        }
        // Windows a repris une disposition « même image » enregistrée (session Même image
        // précédente) : l'écran virtuel n'a pas de bureau à lui tant qu'il n'est pas étendu
        // (constaté le 2026-12-03 : « n'est pas apparu en 5 s »)
        if !etendu && !miroir_avant && miroir_actif() {
            // SAFETY: drapeaux seuls, sans tableau.
            let _ = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
            etendu = true;
        }
        if debut.elapsed() > Duration::from_secs(5) {
            return Err("l'écran virtuel n'est pas apparu en 5 s".into());
        }
        // Réagir dès les premiers rafraîchissements après le branchement,
        // puis revenir au rythme habituel si Windows tarde à publier la sortie.
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    // Éviter un deuxième changement de mode si Windows a déjà appliqué
    // ET enregistré le mode demandé. En cas de doute, garder le chemin complet.
    if [ENUM_CURRENT_SETTINGS, ENUM_REGISTRY_SETTINGS]
        .into_iter()
        .all(|choix| {
            lire_mode(&nom, choix).is_some_and(|m| correspond(&m, largeur, hauteur, frequence))
        })
    {
        return Ok(nom);
    }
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
            verifier_mode(&nom, largeur, hauteur, frequence)?;
            return Ok(nom);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(format!(
        "mode {largeur} × {hauteur} à {frequence} Hz refusé par Windows (code {})",
        dernier.0
    ))
}

fn correspond(m: &DEVMODEW, largeur: u32, hauteur: u32, frequence: u32) -> bool {
    (m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency) == (largeur, hauteur, frequence)
}

/// Le mode que Windows applique à l'écran `nom`, relu, doit être celui demandé
fn verifier_mode(nom: &str, largeur: u32, hauteur: u32, frequence: u32) -> Result<(), String> {
    let lu = mode_actuel(nom).ok_or_else(|| format!("mode de {nom} illisible"))?;
    if !correspond(&lu, largeur, hauteur, frequence) {
        return Err(format!(
            "{nom} est en {} × {} à {} Hz au lieu de {largeur} × {hauteur} à {frequence} Hz",
            lu.dmPelsWidth, lu.dmPelsHeight, lu.dmDisplayFrequency
        ));
    }
    Ok(())
}

// --- Session : l'écran du PC selon le mode choisi (conception 3.4, `ecran_session`) ---

/// Début de session, selon le mode (déjà ramené à un mode possible, voir
/// `EtatEcran::appliquer`) :
/// - Éteint : écran virtuel au mode de l'appareil, **seul allumé** et principal ;
/// - Côte à côte : écran virtuel principal au mode de l'appareil, écrans du PC allumés à sa droite,
///   à leur définition ;
/// - Même image : « dupliquer » de Windows, bureau à la définition de l'appareil, recopié sur les
///   écrans du PC (bandes noires si leur format diffère) ;
/// - Tel quel : aucun écran virtuel.
///
/// La disposition est enregistrée dans Windows (`SDC_SAVE_TO_DATABASE`) pour l'ensemble « écrans
/// du PC + écran virtuel » : sans cela, Windows rallumait l'écran du PC 1 à 5 s plus tard (constaté
/// avec vdisplay, d'où le gardien du profil téléphone). À la session suivante, Windows la reprend
/// dès que l'écran virtuel apparaît, puis le mode de cette session impose la sienne. Une ancienne
/// définition enregistrée ne peut pas revenir : l'écran virtuel n'expose que le mode de
/// l'appareil. La disposition des écrans du PC seuls, elle, n'est jamais touchée : Windows la
/// reprend quand l'écran virtuel disparaît.
pub fn debut_session(
    dossier: &Path,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
    mode: Mode,
) -> Result<String, String> {
    // Session interrompue avant sa fin : écrans du PC d'abord rendus à leur fréquence
    let _ = retablir_frequences(dossier);
    let session = frequence / MULTIPLE_ECRAN_VIRTUEL;
    match mode {
        Mode::Telquel => {
            // Un écran virtuel resté d'une session interrompue serait capturé à la place
            let retires = if virtuel_actif()? { activer(false)? } else { 0 };
            let frequence_pc = adapter_frequence(dossier, &cible_capture(Mode::Telquel)?, session)?;
            Ok(format!(
                "écran du PC tel quel, sans écran virtuel{} ; {frequence_pc}",
                if retires > 0 {
                    " (écran virtuel d'avant retiré)"
                } else {
                    ""
                }
            ))
        }
        Mode::Eteint => {
            let nom = afficher_nom(dossier, largeur, hauteur, frequence, false)?;
            let eteints = garder_seul(&nom)?;
            verifier_mode(&nom, largeur, hauteur, frequence)?;
            let d = disposition_active()?;
            if d.chemins.len() != 1 {
                return Err(format!(
                    "{} écrans encore allumés au lieu du seul écran virtuel",
                    d.chemins.len()
                ));
            }
            Ok(format!(
                "{nom}, {largeur} × {hauteur} à {frequence} Hz, seul écran allumé ({eteints} écran(s) du PC éteint(s))"
            ))
        }
        Mode::Cote => {
            let nom = afficher_nom(dossier, largeur, hauteur, frequence, false)?;
            let a_cote = cote_a_cote(&nom)?;
            verifier_mode(&nom, largeur, hauteur, frequence)?;
            Ok(format!(
                "{nom}, {largeur} × {hauteur} à {frequence} Hz, principal, {a_cote} écran(s) du PC à côté"
            ))
        }
        Mode::Meme => {
            let nom = afficher_nom(dossier, largeur, hauteur, frequence, false)?;
            // Le miroir copie les écrans du PC : chacun à la fréquence qui suit la session,
            // réglée avant « dupliquer », qui garde le mode de chaque écran
            let d = disposition_active()?;
            let mut pc: Vec<String> = d
                .chemins
                .iter()
                .filter_map(nom_source)
                .filter(|n| *n != nom)
                .collect();
            pc.sort_unstable();
            pc.dedup();
            let frequences = pc
                .iter()
                .map(|n| adapter_frequence(dossier, n, session))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(format!(
                "{} ; {}",
                miroir(&nom, largeur, hauteur)?,
                frequences.join(", ")
            ))
        }
    }
}

/// Vrai si deux écrans allumés au moins partagent une source (miroir)
fn miroir_actif() -> bool {
    disposition_active().is_ok_and(|d| d.chemins.len() > sources(&d).len())
}

/// Sources distinctes des écrans allumés (un miroir n'en a qu'une)
fn sources(d: &Disposition) -> Vec<(i32, u32, u32)> {
    let mut v: Vec<(i32, u32, u32)> = d
        .chemins
        .iter()
        .map(|c| {
            (
                c.sourceInfo.adapterId.HighPart,
                c.sourceInfo.adapterId.LowPart,
                c.sourceInfo.id,
            )
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Même image : topologie « dupliquer » de Windows (comme Windows + P), le bureau à la
/// définition de l'appareil ; disposition enregistrée.
///
/// Essai du 2026-12-03 : Windows recopie l'écran virtuel (IddCx) sur l'écran d'une carte NVIDIA
/// par cette topologie ; une source commune demandée chemin par chemin est refusée (« paramètre
/// incorrect »). La source du miroir est alors celle de l'écran du PC.
///
/// Chaque écran garde le mode qu'il avait avant (définition et fréquence) : laissé au choix de
/// Windows, l'écran du PC passait à 60 Hz (2560 × 1440 à 120 Hz, essai du 2026-12-10), et la
/// capture avec lui.
fn miroir(nom: &str, largeur: u32, hauteur: u32) -> Result<String, String> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_MODE_INFO_TYPE_TARGET, DISPLAYCONFIG_SCALING_ASPECTRATIOCENTEREDMAX,
    };
    let erreur = |quoi: &str, r: i32| {
        format!(
            "{quoi} : {}",
            windows::core::Error::from_hresult(WIN32_ERROR(r as u32).to_hresult())
        )
    };
    // Mode de chaque écran avant « dupliquer », par carte et sortie
    let avant = disposition_active()?;
    let modes_avant: Vec<(
        (i32, u32, u32),
        DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_RATIONAL,
    )> = avant
        .chemins
        .iter()
        .filter_map(|c| {
            // SAFETY: index simple (sans QDC_VIRTUAL_MODE_AWARE).
            let i = unsafe { c.targetInfo.Anonymous.modeInfoIdx } as usize;
            let m = avant.modes.get(i)?;
            (m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET).then_some((
                cle_cible(c),
                *m,
                c.targetInfo.refreshRate,
            ))
        })
        .collect();
    // SAFETY: drapeaux seuls, sans tableau.
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_CLONE) };
    if r != 0 {
        return Err(erreur("« dupliquer » refusé par Windows", r));
    }
    let debut = Instant::now();
    let d = loop {
        let d = disposition_active()?;
        if d.chemins.len() >= 2 && sources(&d).len() == 1 {
            break d;
        }
        if debut.elapsed() > Duration::from_secs(3) {
            return Err(format!(
                "pas de même image après « dupliquer » ({} écran(s) allumé(s), {} source(s))",
                d.chemins.len(),
                sources(&d).len()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    source_de(&d, &d.chemins[0]).ok_or("mode du miroir introuvable")?;
    let mut chemins = d.chemins.clone();
    let mut modes = d.modes.clone();
    // La définition de l'appareil est imposée, les écrans du PC la mettent à l'échelle sans la
    // déformer, chacun dans son mode d'avant (ou au choix de Windows s'il était éteint)
    // SAFETY: index simple (sans QDC_VIRTUAL_MODE_AWARE).
    let i = (unsafe { d.chemins[0].sourceInfo.Anonymous.modeInfoIdx }) as usize;
    modes[i].Anonymous.sourceMode.width = largeur;
    modes[i].Anonymous.sourceMode.height = hauteur;
    for c in &mut chemins {
        c.targetInfo.scaling = DISPLAYCONFIG_SCALING_ASPECTRATIOCENTEREDMAX;
        let cle = cle_cible(c);
        match modes_avant.iter().find(|(k, _, _)| *k == cle) {
            Some((_, mode, frequence)) => {
                modes.push(*mode);
                c.targetInfo.Anonymous.modeInfoIdx = (modes.len() - 1) as u32;
                c.targetInfo.refreshRate = *frequence;
            }
            None => c.targetInfo.Anonymous.modeInfoIdx = MODE_ABSENT,
        }
    }
    // SAFETY: chemins et modes relus à l'instant, cohérents entre eux.
    let r = unsafe {
        SetDisplayConfig(
            Some(&chemins),
            Some(&modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if r != 0 {
        return Err(erreur(
            &format!("même image en {largeur} × {hauteur} refusée par Windows"),
            r,
        ));
    }
    let apres = disposition_active()?;
    let s = apres
        .chemins
        .first()
        .and_then(|c| source_de(&apres, c))
        .ok_or("mode du miroir introuvable")?;
    if sources(&apres).len() != 1 || (s.width, s.height) != (largeur, hauteur) {
        return Err(format!(
            "même image incomplète : {} source(s), {} × {}",
            sources(&apres).len(),
            s.width,
            s.height
        ));
    }
    Ok(format!(
        "{nom} et {} écran(s) du PC, même image en {largeur} × {hauteur}",
        apres.chemins.len() - 1
    ))
}

/// Carte et sortie d'un chemin (identité de l'écran, stable d'une disposition à l'autre)
fn cle_cible(c: &DISPLAYCONFIG_PATH_INFO) -> (i32, u32, u32) {
    (
        c.targetInfo.adapterId.HighPart,
        c.targetInfo.adapterId.LowPart,
        c.targetInfo.id,
    )
}

/// Chemin d'affichage actif (DISPLAYCONFIG_PATH_ACTIVE)
const CHEMIN_ACTIF: u32 = 0x1;

/// Écran virtuel `nom` principal en (0, 0), écrans du PC allumés à sa droite, alignés en haut, à
/// leur définition et dans leur disposition entre eux ; disposition enregistrée. Rend le nombre
/// d'écrans du PC allumés.
fn cote_a_cote(nom: &str) -> Result<usize, String> {
    let autres = |d: &Disposition| {
        d.chemins
            .iter()
            .filter(|c| nom_source(c).as_deref() != Some(nom))
            .count()
    };
    if autres(&disposition_active()?) == 0 {
        // Windows a repris la disposition « écran virtuel seul » d'une session Éteint : écrans
        // du PC rallumés en mode étendu, puis placés
        // SAFETY: drapeaux seuls, sans tableau.
        let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
        if r != 0 {
            return Err(format!(
                "écrans du PC impossibles à rallumer : {}",
                windows::core::Error::from_hresult(WIN32_ERROR(r as u32).to_hresult())
            ));
        }
        let debut = Instant::now();
        while autres(&disposition_active()?) == 0 {
            if debut.elapsed() > Duration::from_secs(3) {
                return Err("aucun écran du PC rallumé en 3 s".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let d = disposition_active()?;
    let index_source = |c: &DISPLAYCONFIG_PATH_INFO| {
        // SAFETY: index simple (sans QDC_VIRTUAL_MODE_AWARE).
        (unsafe { c.sourceInfo.Anonymous.modeInfoIdx }) as usize
    };
    let virtuel = d
        .chemins
        .iter()
        .find(|c| nom_source(c).as_deref() == Some(nom))
        .copied()
        .ok_or_else(|| format!("{nom} absent des écrans allumés"))?;
    let i_virtuel = index_source(&virtuel);
    let source = |i: usize| {
        d.modes
            .get(i)
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            // SAFETY: mode de type source, vérifié par le filtre.
            .map(|m| unsafe { m.Anonymous.sourceMode })
    };
    let largeur_virtuel = source(i_virtuel)
        .ok_or_else(|| format!("mode de {nom} introuvable"))?
        .width as i32;
    // Sources des écrans du PC (deux écrans en miroir partagent la leur : une seule fois)
    let mut sources_pc: Vec<usize> = d
        .chemins
        .iter()
        .map(index_source)
        .filter(|&i| i != i_virtuel)
        .collect();
    sources_pc.sort_unstable();
    sources_pc.dedup();
    let positions: Vec<POINTL> = sources_pc
        .iter()
        .filter_map(|&i| source(i).map(|s| s.position))
        .collect();
    let (min_x, min_y) = (
        positions.iter().map(|p| p.x).min().unwrap_or(0),
        positions.iter().map(|p| p.y).min().unwrap_or(0),
    );
    let mut modes = d.modes.clone();
    for &i in &sources_pc {
        if let Some(s) = source(i) {
            // Mode de type source (filtré par `source`) : écriture dans le bon champ de l'union
            modes[i].Anonymous.sourceMode.position = POINTL {
                x: largeur_virtuel + s.position.x - min_x,
                y: s.position.y - min_y,
            };
        }
    }
    modes[i_virtuel].Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
    // SAFETY: chemins et modes actifs relus à l'instant, cohérents entre eux.
    let r = unsafe {
        SetDisplayConfig(
            Some(&d.chemins),
            Some(&modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if r != 0 {
        return Err(format!(
            "disposition côte à côte refusée par Windows : {}",
            windows::core::Error::from_hresult(WIN32_ERROR(r as u32).to_hresult())
        ));
    }
    let apres = disposition_active()?;
    let principal = apres
        .chemins
        .iter()
        .find(|c| nom_source(c).as_deref() == Some(nom))
        .and_then(|c| source_de(&apres, c))
        .is_some_and(|s| s.position.x == 0 && s.position.y == 0);
    if !principal {
        return Err(format!(
            "{nom} n'est pas l'écran principal après la mise en place"
        ));
    }
    Ok(autres(&apres))
}

/// Mode source d'un chemin de la disposition
fn source_de(
    d: &Disposition,
    c: &DISPLAYCONFIG_PATH_INFO,
) -> Option<windows::Win32::Devices::Display::DISPLAYCONFIG_SOURCE_MODE> {
    // SAFETY: index simple (sans QDC_VIRTUAL_MODE_AWARE).
    let i = unsafe { c.sourceInfo.Anonymous.modeInfoIdx } as usize;
    d.modes
        .get(i)
        .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        // SAFETY: mode de type source, vérifié par le filtre.
        .map(|m| unsafe { m.Anonymous.sourceMode })
}

/// Essai du miroir (« Même image ») avec l'écran virtuel `nom` affiché : trois façons de le
/// demander à Windows, chacune notée (code et disposition obtenue). Les écrans reviennent en
/// mode étendu à la fin. Développement seulement (`essai-ecran miroir`).
pub fn essayer_miroir(nom: &str) -> Vec<String> {
    let mut notes = Vec::new();
    let decrire = || decrire_disposition().map_or_else(|e| e, |l| l.join(" | "));
    let code = |r: i32| {
        if r == 0 {
            "accepté".to_owned()
        } else {
            format!(
                "refusé ({})",
                windows::core::Error::from_hresult(WIN32_ERROR(r as u32).to_hresult())
            )
        }
    };
    // SAFETY: drapeaux seuls, sans tableau.
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    std::thread::sleep(Duration::from_millis(1500));
    notes.push(format!("Étendre : {} ; {}", code(r), decrire()));

    // 1. Topologie « dupliquer » de Windows (comme Windows + P)
    // SAFETY: drapeaux seuls, sans tableau.
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_CLONE) };
    std::thread::sleep(Duration::from_millis(1500));
    notes.push(format!(
        "Dupliquer (Windows + P) : {} ; {}",
        code(r),
        decrire()
    ));
    // SAFETY: idem.
    let _ = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    std::thread::sleep(Duration::from_millis(1500));

    // 2 et 3. Une source pour deux cibles, demandée explicitement (validation seule)
    match disposition_active() {
        Ok(d) => {
            let virtuel = d
                .chemins
                .iter()
                .find(|c| nom_source(c).as_deref() == Some(nom))
                .copied();
            let pc = d
                .chemins
                .iter()
                .find(|c| nom_source(c).as_deref() != Some(nom))
                .copied();
            match (virtuel, pc) {
                (Some(v), Some(p)) => {
                    for (etiquette, source, cible, autre) in [
                        ("écran du PC sur la source de l'écran virtuel", v, p, v),
                        ("écran virtuel sur la source de l'écran du PC", p, v, p),
                    ] {
                        let mut copie = cible;
                        copie.sourceInfo = source.sourceInfo;
                        copie.targetInfo.Anonymous.modeInfoIdx = MODE_ABSENT;
                        let chemins = [autre, copie];
                        // SAFETY: chemins et modes relus à l'instant ; validation sans effet.
                        let r = unsafe {
                            SetDisplayConfig(
                                Some(&chemins),
                                Some(&d.modes),
                                SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
                            )
                        };
                        notes.push(format!("Miroir, {etiquette} : {}", code(r)));
                        if r == 0 {
                            // SAFETY: même configuration, appliquée cette fois.
                            let r = unsafe {
                                SetDisplayConfig(
                                    Some(&chemins),
                                    Some(&d.modes),
                                    SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
                                )
                            };
                            std::thread::sleep(Duration::from_millis(1500));
                            notes.push(format!("  appliqué : {} ; {}", code(r), decrire()));
                            // SAFETY: drapeaux seuls, sans tableau.
                            let _ = unsafe {
                                SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND)
                            };
                            std::thread::sleep(Duration::from_millis(1500));
                        }
                    }
                }
                _ => notes.push(format!(
                    "Miroir explicite non essayé : écran virtuel ou écran du PC éteint ({})",
                    decrire()
                )),
            }
        }
        Err(e) => notes.push(format!("Disposition illisible : {e}")),
    }
    notes.push(format!("Fin (étendre) : {}", decrire()));
    notes
}

/// Relève ce que l'écran du PC sait faire, dans la session de la console. `precedent` garde la
/// définition connue quand l'écran du PC est éteint (session Éteint en cours). `complet` : avec
/// le matériel et la disposition (diagnostic), plus lent (DirectX).
pub fn relever(precedent: &EtatEcran, complet: bool) -> EtatEcran {
    let mut e = EtatEcran {
        releve: crate::ecran_session::maintenant(),
        ..Default::default()
    };
    bureau_de_saisie();
    let mut erreurs = Vec::new();
    match noeuds() {
        Ok(n) => e.pilote = !n.is_empty(),
        Err(err) => erreurs.push(format!("pilote : {err}")),
    }
    match ecrans_du_pc() {
        Ok((n, definition)) => {
            e.ecrans_pc = n;
            let (l, h) = definition
                .or_else(|| {
                    (precedent.largeur > 0).then_some((precedent.largeur, precedent.hauteur))
                })
                .unwrap_or((0, 0));
            (e.largeur, e.hauteur) = (l, h);
        }
        Err(err) => {
            erreurs.push(format!("écrans : {err}"));
            (e.ecrans_pc, e.largeur, e.hauteur) =
                (precedent.ecrans_pc, precedent.largeur, precedent.hauteur);
        }
    }
    if complet {
        match crate::materiel::detecter() {
            Ok(m) => {
                e.carte = m.carte_encodeur().map(|c| c.nom.clone());
                e.materiel.extend(m.to_string().lines().map(str::to_owned));
                e.materiel.push(format!(
                    "Carte de l'encodeur et de l'écran virtuel : {}",
                    e.carte.as_deref().unwrap_or("aucune (encodage logiciel)")
                ));
            }
            Err(err) => erreurs.push(format!("matériel : {err}")),
        }
        if let Ok(lignes) = decrire_disposition() {
            e.materiel
                .extend(lignes.into_iter().map(|l| format!("Allumé : {l}")));
        }
    }
    if !erreurs.is_empty() {
        e.erreur = Some(erreurs.join(" ; "));
    }
    e
}

/// Le fil courant passe sur le bureau de saisie (écran de verrouillage compris) : la
/// disposition des écrans n'est lisible que depuis lui. Sans effet si c'est impossible.
fn bureau_de_saisie() {
    use windows::Win32::System::StationsAndDesktops::{
        DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, OpenInputDesktop, SetThreadDesktop,
    };
    // SAFETY: le bureau ouvert reste attaché au fil (non fermé) jusqu'à la fin du processus.
    unsafe {
        if let Ok(bureau) = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(0x1000_0000), // GENERIC_ALL
        ) {
            let _ = SetThreadDesktop(bureau);
        }
    }
}

/// Écrans du PC branchés (cibles disponibles d'une vraie carte graphique, hors écrans virtuels
/// de tout logiciel) et définition du principal d'entre eux s'il est allumé, sinon sa
/// définition native
fn ecrans_du_pc() -> Result<(u32, Option<(u32, u32)>), String> {
    let (mut nc, mut nm) = (0u32, 0u32);
    // SAFETY: sorties dans des variables locales.
    let r = unsafe { GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &mut nc, &mut nm) };
    if r.is_err() {
        return Err(format!(
            "écrans : {}",
            windows::core::Error::from_hresult(r.to_hresult())
        ));
    }
    let mut chemins = vec![DISPLAYCONFIG_PATH_INFO::default(); nc as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: tableaux aux tailles annoncées.
    let r = unsafe {
        QueryDisplayConfig(
            QDC_ALL_PATHS,
            &mut nc,
            chemins.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
    };
    if r.is_err() {
        return Err(format!(
            "écrans : {}",
            windows::core::Error::from_hresult(r.to_hresult())
        ));
    }
    chemins.truncate(nc as usize);
    modes.truncate(nm as usize);
    let d = Disposition { chemins, modes };
    let mut vues: Vec<(i32, u32, u32)> = Vec::new();
    let mut definition: Option<(u32, u32, bool)> = None;
    let mut native: Option<(u32, u32)> = None;
    for c in &d.chemins {
        let t = c.targetInfo;
        if !t.targetAvailable.as_bool() || adaptateur_virtuel(t.adapterId) {
            continue;
        }
        let cle = (t.adapterId.HighPart, t.adapterId.LowPart, t.id);
        if !vues.contains(&cle) {
            vues.push(cle);
            if native.is_none() {
                native = definition_native(t.adapterId, t.id);
            }
        }
        if c.flags & CHEMIN_ACTIF != 0
            && let Some(s) = source_de(&d, c)
        {
            let principal = s.position.x == 0 && s.position.y == 0;
            if definition.is_none_or(|(_, _, p)| !p && principal) {
                definition = Some((s.width, s.height, principal));
            }
        }
    }
    Ok((
        vues.len() as u32,
        definition.map(|(l, h, _)| (l, h)).or(native),
    ))
}

/// Vrai si l'adaptateur est un périphérique racine (écran virtuel d'Accio PC ou d'un autre
/// logiciel : `\\?\ROOT#…`), faux pour une vraie carte (`\\?\PCI#…`, `\\?\USB#…`)
fn adaptateur_virtuel(adaptateur: windows::Win32::Foundation::LUID) -> bool {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_ADAPTER_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
    };
    let mut n = DISPLAYCONFIG_ADAPTER_NAME::default();
    n.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
    n.header.size = size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32;
    n.header.adapterId = adaptateur;
    // SAFETY: en-tête suivi de sa structure complète, à la taille annoncée.
    if unsafe { DisplayConfigGetDeviceInfo(&mut n.header) } != 0 {
        return false;
    }
    let fin = n
        .adapterDevicePath
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(n.adapterDevicePath.len());
    String::from_utf16_lossy(&n.adapterDevicePath[..fin])
        .to_ascii_uppercase()
        .starts_with("\\\\?\\ROOT#")
}

/// Définition native (préférée) d'un écran
fn definition_native(
    adaptateur: windows::Win32::Foundation::LUID,
    cible: u32,
) -> Option<(u32, u32)> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE, DISPLAYCONFIG_TARGET_PREFERRED_MODE,
    };
    let mut m = DISPLAYCONFIG_TARGET_PREFERRED_MODE::default();
    m.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE;
    m.header.size = size_of::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>() as u32;
    m.header.adapterId = adaptateur;
    m.header.id = cible;
    // SAFETY: en-tête suivi de sa structure complète, à la taille annoncée.
    (unsafe { DisplayConfigGetDeviceInfo(&mut m.header) } == 0 && m.width > 0)
        .then_some((m.width, m.height))
}

/// Délai maximal d'une désactivation. Constaté une fois le 2026-12-02 : l'appel est resté sans
/// réponse plus de 9 min, sans que le pilote reçoive de demande d'arrêt (cause inconnue).
const DELAI_DESACTIVATION: Duration = Duration::from_secs(10);

/// `f` sur un fil, attendu au plus `delai` ; `None` s'il ne répond pas (le fil reste en attente
/// jusqu'à la fin du processus)
fn avec_delai<T: Send + 'static>(
    delai: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (envoi, reception) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = envoi.send(f());
    });
    reception.recv_timeout(delai).ok()
}

/// Fin de session : écran virtuel retiré ; Windows rallume les écrans du PC avec leur
/// disposition d'avant la session. Si la désactivation ne répond pas, les écrans du PC sont
/// rallumés quand même : l'écran du PC ne reste jamais éteint.
pub fn fin_session(dossier: &Path) -> Result<String, String> {
    let message = fin_session_ecrans()?;
    let retablies = retablir_frequences(dossier);
    Ok(if retablies.is_empty() {
        message
    } else {
        format!("{message} ; {}", retablies.join(", "))
    })
}

fn fin_session_ecrans() -> Result<String, String> {
    // Aucune autre disposition demandée avant le retrait : à la fin d'une session Même image,
    // repasser en mode étendu faisait reprendre sa capture au moteur, qui tenait alors l'écran
    // virtuel et en refusait le retrait (essai du 2026-12-03 à 07:29 : code 23, écran virtuel
    // resté allumé jusqu'à la session suivante)
    let rallumer = || {
        // SAFETY: drapeaux seuls, sans tableau (topologie « étendre »).
        unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) }
    };
    let retires = match avec_delai(DELAI_DESACTIVATION, || activer(false)) {
        Some(Ok(n)) => n,
        // L'écran du PC ne reste jamais éteint
        Some(Err(e)) => {
            let r = rallumer();
            return Err(format!(
                "{e} : écrans du PC rallumés en mode étendu (code {r})"
            ));
        }
        None => {
            let r = rallumer();
            return Err(format!(
                "désactivation de l'écran virtuel sans réponse en {} s : écrans du PC rallumés en mode étendu (code {r})",
                DELAI_DESACTIVATION.as_secs()
            ));
        }
    };
    let debut = Instant::now();
    while debut.elapsed() < Duration::from_secs(5) {
        let d = disposition_active()?;
        if !d.chemins.is_empty() && ecran_branche().is_none() {
            return Ok(format!(
                "écran virtuel retiré ({retires} périphérique) ; {} écran(s) du PC allumé(s)",
                d.chemins.len()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Aucun écran rallumé par Windows : on le demande, et on le dit
    // SAFETY: drapeaux seuls, sans tableau (topologie enregistrée « étendre »).
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    let n = disposition_active()?.chemins.len();
    Ok(format!(
        "écran virtuel retiré ; aucun écran du PC rallumé par Windows en 5 s, mode étendu demandé (code {r}) : {n} écran(s) allumé(s)"
    ))
}

/// Capture native déjà arrêtée : rend un écran au bureau avant de retirer son unique sortie.
/// Sans écran physique branché, le retrait conserve le parcours sans écran du compagnon.
pub fn preparer_fin_native() -> Result<(), String> {
    let Some(nom) = ecran_branche() else {
        return Ok(());
    };
    let autres = |d: &Disposition| {
        d.chemins
            .iter()
            .any(|c| nom_source(c).as_deref() != Some(&nom))
    };
    if autres(&disposition_active()?) || ecrans_du_pc()?.0 == 0 {
        return Ok(());
    }
    // SAFETY: drapeaux seuls ; la capture est arrêtée avant toute modification de topologie.
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    if r != 0 {
        return Err(format!("restauration du bureau avant retrait : code {r}"));
    }
    let fin = Instant::now() + Duration::from_secs(3);
    while !autres(&disposition_active()?) {
        if Instant::now() >= fin {
            return Err("aucun écran du PC actif avant retrait de l’écran virtuel".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Vrai si un périphérique de l'écran virtuel est actif (pas désactivé)
pub fn virtuel_actif() -> Result<bool, String> {
    Ok(noeuds()?.into_iter().any(|noeud| {
        let mut etat = CM_DEVNODE_STATUS_FLAGS(0);
        let mut probleme = CM_PROB(0);
        // SAFETY: nœud de périphérique valide ; sorties dans des variables locales.
        let lu = unsafe { CM_Get_DevNode_Status(&mut etat, &mut probleme, noeud, 0) };
        !(lu == CR_SUCCESS && (etat.0 & DN_HAS_PROBLEM.0) != 0 && probleme == CM_PROB_DISABLED)
    }))
}

/// Désactivation sans session ouverte (filet de sécurité du service quand personne n'est à la
/// console), avec le même délai maximal. Rend le nombre de périphériques désactivés.
pub fn retirer_sans_session() -> Result<usize, String> {
    avec_delai(DELAI_DESACTIVATION, || activer(false)).unwrap_or_else(|| {
        Err(format!(
            "désactivation sans réponse en {} s",
            DELAI_DESACTIVATION.as_secs()
        ))
    })
}

/// Écrans allumés : « \\.\DISPLAYn L × H à F Hz en (x, y) » (diagnostic, essais)
pub fn decrire_disposition() -> Result<Vec<String>, String> {
    let d = disposition_active()?;
    Ok(d.chemins
        .iter()
        .map(|c| {
            let nom = nom_source(c).unwrap_or_else(|| "?".into());
            let f = c.targetInfo.refreshRate;
            let hz = if f.Denominator == 0 {
                0
            } else {
                (f.Numerator + f.Denominator / 2) / f.Denominator
            };
            // SAFETY: index simple (sans QDC_VIRTUAL_MODE_AWARE).
            let i = unsafe { c.sourceInfo.Anonymous.modeInfoIdx } as usize;
            match d.modes.get(i) {
                Some(m) if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE => {
                    // SAFETY: mode de type source, vérifié ci-dessus.
                    let s = unsafe { m.Anonymous.sourceMode };
                    format!(
                        "{nom} {} × {} à {hz} Hz en ({}, {})",
                        s.width, s.height, s.position.x, s.position.y
                    )
                }
                _ => format!("{nom} (mode inconnu) à {hz} Hz"),
            }
        })
        .collect())
}

/// Fréquence de l'écran du PC pour une session à `session` images par seconde, quand la capture
/// le copie (Même image, Tel quel) : le flux ne peut pas aller plus vite que lui, et des images
/// régulières demandent un multiple exact du rythme de la session.
/// - la fréquence actuelle est un multiple : gardée ;
/// - sinon, un multiple disponible : le double d'abord (comme l'écran virtuel), puis le rythme
///   lui-même, puis le plus petit des autres ;
/// - sinon, écran plus lent que la session : sa fréquence la plus haute ;
/// - sinon (75 ou 165 Hz pour 60 ou 120, par exemple) : gardée, rien de plus régulier n'existe.
pub fn choisir_frequence(actuelle: u32, disponibles: &[u32], session: u32) -> u32 {
    if session == 0 {
        return actuelle;
    }
    // Les fréquences NTSC sont arrondies (59, 119, 143 Hz) : 1 Hz d'écart toléré
    let multiple = |f: u32| -> Option<u32> {
        let k = (f + session / 2) / session;
        (k >= 1 && f.abs_diff(k * session) <= 1).then_some(k)
    };
    if multiple(actuelle).is_some() {
        return actuelle;
    }
    let rang = |k: u32| match k {
        2 => 0,
        1 => 1,
        k => k,
    };
    if let Some(f) = disponibles
        .iter()
        .copied()
        .filter_map(|f| multiple(f).map(|k| (rang(k), f)))
        .min()
        .map(|(_, f)| f)
    {
        return f;
    }
    if actuelle < session {
        return disponibles.iter().copied().fold(actuelle, u32::max);
    }
    actuelle
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct FrequenceAvant {
    nom: String,
    largeur: u32,
    hauteur: u32,
    frequence: u32,
}

fn mode_actuel(nom: &str) -> Option<DEVMODEW> {
    lire_mode(nom, ENUM_CURRENT_SETTINGS)
}

fn lire_mode(nom: &str, choix: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let nom_w = large(nom);
    let mut lu = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: nom terminé par un zéro ; structure à la taille annoncée.
    unsafe { EnumDisplaySettingsW(PCWSTR(nom_w.as_ptr()), choix, &mut lu) }
        .as_bool()
        .then_some(lu)
}

/// Fréquences que l'écran `nom` propose à sa définition actuelle
fn frequences_disponibles(nom: &str, actuel: &DEVMODEW) -> Vec<u32> {
    let nom_w = large(nom);
    let mut v = Vec::new();
    for i in 0.. {
        let mut m = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: nom terminé par un zéro ; index lu jusqu'au refus ; structure à la taille annoncée.
        if !unsafe {
            EnumDisplaySettingsW(
                PCWSTR(nom_w.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut m,
            )
        }
        .as_bool()
        {
            break;
        }
        if (m.dmPelsWidth, m.dmPelsHeight, m.dmBitsPerPel)
            == (actuel.dmPelsWidth, actuel.dmPelsHeight, actuel.dmBitsPerPel)
            && m.dmDisplayFrequency > 1
        {
            v.push(m.dmDisplayFrequency);
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// Met l'écran du PC `nom` à la fréquence qui suit le mieux une session à `session` i/s
/// (`choisir_frequence`), sans l'enregistrer : la fréquence d'origine est notée et rétablie en fin
/// de session. Rend ce qui a été fait, pour le journal de la session.
fn adapter_frequence(dossier: &Path, nom: &str, session: u32) -> Result<String, String> {
    let actuel = mode_actuel(nom).ok_or_else(|| format!("mode de {nom} illisible"))?;
    let avant = actuel.dmDisplayFrequency;
    let choisie = choisir_frequence(avant, &frequences_disponibles(nom, &actuel), session);
    if choisie == avant {
        return Ok(format!("{nom} à {avant} Hz"));
    }
    let chemin = dossier.join(FICHIER_FREQUENCES);
    let mut notees: Vec<FrequenceAvant> = std::fs::read_to_string(&chemin)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !notees.iter().any(|f| f.nom == nom) {
        notees.push(FrequenceAvant {
            nom: nom.to_owned(),
            largeur: actuel.dmPelsWidth,
            hauteur: actuel.dmPelsHeight,
            frequence: avant,
        });
        crate::ecran_session::ecrire_json(&chemin, &notees)?;
    }
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        dmPelsWidth: actuel.dmPelsWidth,
        dmPelsHeight: actuel.dmPelsHeight,
        dmDisplayFrequency: choisie,
        ..Default::default()
    };
    let nom_w = large(nom);
    // SAFETY: nom terminé par un zéro ; mode à la bonne taille ; changement non enregistré.
    let r = unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(nom_w.as_ptr()),
            Some(&raw mut mode),
            None,
            CDS_TYPE(0),
            None,
        )
    };
    if r != DISP_CHANGE_SUCCESSFUL {
        return Ok(format!(
            "{nom} à {avant} Hz ({choisie} Hz refusé par Windows, code {})",
            r.0
        ));
    }
    Ok(format!("{nom} passé de {avant} à {choisie} Hz"))
}

/// Rend aux écrans du PC la fréquence notée avant la session (fin de session, ou début de la
/// suivante après une interruption). Rend ce qui a été rétabli.
pub fn retablir_frequences(dossier: &Path) -> Vec<String> {
    let chemin = dossier.join(FICHIER_FREQUENCES);
    let Some(notees) = std::fs::read_to_string(&chemin)
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<FrequenceAvant>>(&t).ok())
    else {
        return Vec::new();
    };
    let mut faits = Vec::new();
    for f in &notees {
        let Some(actuel) = mode_actuel(&f.nom) else {
            continue;
        };
        if (actuel.dmPelsWidth, actuel.dmPelsHeight) != (f.largeur, f.hauteur)
            || actuel.dmDisplayFrequency == f.frequence
        {
            continue;
        }
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
            dmPelsWidth: f.largeur,
            dmPelsHeight: f.hauteur,
            dmDisplayFrequency: f.frequence,
            ..Default::default()
        };
        let nom_w = large(&f.nom);
        // SAFETY: nom terminé par un zéro ; mode à la bonne taille.
        let r = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(nom_w.as_ptr()),
                Some(&raw mut mode),
                None,
                CDS_TYPE(0),
                None,
            )
        };
        faits.push(if r == DISP_CHANGE_SUCCESSFUL {
            format!("{} revenu à {} Hz", f.nom, f.frequence)
        } else {
            format!("{} : {} Hz non rétabli (code {})", f.nom, f.frequence, r.0)
        });
    }
    let _ = std::fs::remove_file(&chemin);
    faits
}

/// Source GDI actuellement affichée après la préparation du mode Accio.
/// Lecture seule, dans la session interactive : ne pas mémoriser DISPLAYn entre sessions.
/// En miroir, Windows peut utiliser la source de l'écran physique, pas celle d'AccioVDD.
pub fn cible_capture(mode: Mode) -> Result<String, String> {
    let d = disposition_active()?;
    let sources_actives = sources(&d);
    if sources_actives.is_empty() {
        return Err("aucun écran actif pour la capture".into());
    }
    let nom = match mode {
        Mode::Eteint | Mode::Cote => {
            let nom = ecran_branche().ok_or("écran Accio absent de la disposition active")?;
            if mode == Mode::Eteint && sources_actives.len() != 1 {
                return Err("disposition différente du mode écran éteint".into());
            }
            if !d
                .chemins
                .iter()
                .any(|c| nom_source(c).as_deref() == Some(&nom))
            {
                return Err("source de l’écran Accio absente".into());
            }
            nom
        }
        Mode::Meme => {
            if sources_actives.len() != 1 || d.chemins.len() < 2 {
                return Err("disposition différente du mode même image".into());
            }
            d.chemins
                .first()
                .and_then(nom_source)
                .ok_or("source du miroir illisible")?
        }
        Mode::Telquel => {
            let mut principales: Vec<String> = d
                .chemins
                .iter()
                .filter(|c| {
                    source_de(&d, c).is_some_and(|s| s.position.x == 0 && s.position.y == 0)
                })
                .map(|c| nom_source(c).ok_or("source de l’écran principal illisible"))
                .collect::<Result<_, _>>()?;
            principales.sort_unstable();
            principales.dedup();
            if principales.len() != 1 {
                return Err("écran principal absent ou ambigu".into());
            }
            principales.remove(0)
        }
    };
    if !nom
        .strip_prefix(r"\\.\DISPLAY")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err("nom système de l’écran invalide".into());
    }
    Ok(nom)
}

/// Disposition active des écrans : chemins (écrans allumés) et modes
struct Disposition {
    chemins: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

fn disposition_active() -> Result<Disposition, String> {
    for _ in 0..5 {
        let (mut nc, mut nm) = (0u32, 0u32);
        // SAFETY: sorties dans des variables locales.
        let r = unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut nc, &mut nm) };
        if r.is_err() {
            return Err(format!(
                "disposition des écrans : {}",
                windows::core::Error::from_hresult(r.to_hresult())
            ));
        }
        let mut chemins = vec![DISPLAYCONFIG_PATH_INFO::default(); nc as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        // SAFETY: tableaux aux tailles annoncées.
        let r = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut nc,
                chemins.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            )
        };
        // La disposition a changé entre les deux appels : on recommence
        if r == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if r.is_err() {
            return Err(format!(
                "disposition des écrans : {}",
                windows::core::Error::from_hresult(r.to_hresult())
            ));
        }
        chemins.truncate(nc as usize);
        modes.truncate(nm as usize);
        return Ok(Disposition { chemins, modes });
    }
    Err("disposition des écrans : elle change sans cesse".into())
}

/// Identité des sorties et géométrie physique. Le numéro DISPLAY et la fréquence
/// peuvent changer au retrait de la sortie virtuelle sans déplacer le bureau.
pub(crate) fn ecrans_du_bureau() -> Result<Vec<crate::icones::Ecran>, String> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    };
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let d = disposition_active()?;
    let mut ecrans = Vec::new();
    for c in &d.chemins {
        // SAFETY: index simple, sans QDC_VIRTUAL_MODE_AWARE.
        let i = unsafe { c.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let mode = d
            .modes
            .get(i)
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .ok_or("Géométrie du bureau en cours de changement")?;
        // SAFETY: mode source vérifié ci-dessus.
        let source = unsafe { mode.Anonymous.sourceMode };
        let (x, y) = (source.position.x, source.position.y);
        let mut cible = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        cible.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        cible.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        cible.header.adapterId = c.targetInfo.adapterId;
        cible.header.id = c.targetInfo.id;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dx, mut dy) = (0, 0);
        // SAFETY: structures locales dimensionnées. Le moniteur ne sert que pendant ces appels.
        unsafe {
            let moniteur = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
            if DisplayConfigGetDeviceInfo(&mut cible.header) != 0
                || !GetMonitorInfoW(moniteur, &mut info).as_bool()
                || GetDpiForMonitor(moniteur, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err()
            {
                return Err("Écran en cours de changement".into());
            }
        }
        let m = info.rcMonitor;
        let z = info.rcWork;
        if (m.left, m.top, m.right - m.left, m.bottom - m.top)
            != (x, y, source.width as i32, source.height as i32)
        {
            return Err("Coordonnées de l’écran instables".into());
        }
        let id = cible
            .monitorDevicePath
            .split(|&v| v == 0)
            .next()
            .unwrap_or_default();
        ecrans.push(crate::icones::Ecran {
            id: if id.is_empty() {
                format!("sortie-{}", c.targetInfo.id)
            } else {
                String::from_utf16_lossy(id)
            },
            cadre: [x, y, m.right, m.bottom],
            travail: [z.left, z.top, z.right, z.bottom],
            orientation: c.targetInfo.rotation.0,
            dpi: [dx, dy],
            principal: info.dwFlags & 1 != 0,
        });
    }
    if ecrans.is_empty() {
        return Err("Aucun écran actif".into());
    }
    ecrans.sort_unstable();
    Ok(ecrans)
}

/// Nom système (`\\.\DISPLAYn`) de la source d'un chemin
fn nom_source(chemin: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut n = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    n.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    n.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    n.header.adapterId = chemin.sourceInfo.adapterId;
    n.header.id = chemin.sourceInfo.id;
    // SAFETY: en-tête suivi de sa structure complète, à la taille annoncée.
    if unsafe { DisplayConfigGetDeviceInfo(&mut n.header) } != 0 {
        return None;
    }
    let fin = n
        .viewGdiDeviceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(n.viewGdiDeviceName.len());
    Some(String::from_utf16_lossy(&n.viewGdiDeviceName[..fin]))
}

/// L'écran `nom` seul allumé, en (0, 0) donc principal ; disposition enregistrée dans Windows.
/// Rend le nombre d'écrans éteints.
fn garder_seul(nom: &str) -> Result<usize, String> {
    let d = disposition_active()?;
    let chemin = d
        .chemins
        .iter()
        .find(|c| nom_source(c).as_deref() == Some(nom))
        .copied()
        .ok_or_else(|| format!("{nom} absent des écrans allumés"))?;
    // SAFETY: lecture des index de mode (sans QDC_VIRTUAL_MODE_AWARE, ce sont des index simples).
    let (i_source, i_cible) = unsafe {
        (
            chemin.sourceInfo.Anonymous.modeInfoIdx as usize,
            chemin.targetInfo.Anonymous.modeInfoIdx as usize,
        )
    };
    let mut source = *d
        .modes
        .get(i_source)
        .ok_or_else(|| format!("mode de {nom} introuvable"))?;
    // SAFETY: lecture du mode source (infoType SOURCE, vérifié juste après).
    let position = unsafe { source.Anonymous.sourceMode.position };
    if source.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
        return Err(format!("mode de {nom} inattendu"));
    }
    if d.chemins.len() == 1 && position.x == 0 && position.y == 0 {
        return Ok(0);
    }
    source.Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
    let mut p = chemin;
    let mut modes = vec![source];
    p.sourceInfo.Anonymous.modeInfoIdx = 0;
    match d.modes.get(i_cible) {
        Some(cible) => {
            modes.push(*cible);
            p.targetInfo.Anonymous.modeInfoIdx = 1;
        }
        None => p.targetInfo.Anonymous.modeInfoIdx = MODE_ABSENT,
    }
    // SAFETY: un chemin et ses modes, cohérents entre eux.
    let r = unsafe {
        SetDisplayConfig(
            Some(&[p]),
            Some(&modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if r != 0 {
        return Err(format!(
            "écrans du PC impossibles à éteindre : {}",
            windows::core::Error::from_hresult(WIN32_ERROR(r as u32).to_hresult())
        ));
    }
    Ok(d.chemins.len() - 1)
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
    Ok(peripheriques_ecran()?
        .1
        .into_iter()
        .map(|info| info.DevInst)
        .collect())
}

fn peripheriques_ecran() -> Result<(Liste, Vec<SP_DEVINFO_DATA>), String> {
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
            trouves.push(info);
        }
    }
    Ok((liste, trouves))
}

pub fn nombre_peripheriques() -> Result<usize, String> {
    noeuds().map(|n| n.len())
}

/// Crée le périphérique racine et y installe le pilote de `inf`. Vrai : redémarrage demandé
/// par Windows (rare pour un pilote en mode utilisateur).
pub fn installer(inf: &Path) -> Result<bool, String> {
    installer_avec_etat(inf, false)
}

/// Installation du socle : le périphérique reste désactivé jusqu'à une demande de session.
pub fn installer_desactive(inf: &Path) -> Result<bool, String> {
    installer_avec_etat(inf, true)
}

fn installer_avec_etat(inf: &Path, desactive: bool) -> Result<bool, String> {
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
        if desactive {
            use windows::Win32::Devices::DeviceAndDriverInstallation::{
                CONFIGFLAG_DISABLED, SPDRP_CONFIGFLAGS,
            };
            SetupDiSetDeviceRegistryPropertyW(
                liste.0,
                &mut info,
                SPDRP_CONFIGFLAGS,
                Some(&CONFIGFLAG_DISABLED.0.to_le_bytes()),
            )
            .map_err(|e| format!("État initial désactivé : {e}"))?;
        }
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, liste.0, Some(&info))
            .map_err(|e| format!("enregistrement du périphérique : {e}"))?;
    }
    let chemin = large(&inf.to_string_lossy());
    let mut redemarrer = BOOL(0);
    // SAFETY: identifiant et chemin terminés par un zéro.
    let pose = if desactive {
        installer_sans_activation(liste.0, &mut info, inf)
    } else {
        unsafe {
            UpdateDriverForPlugAndPlayDevicesW(
                None,
                PCWSTR(id.as_ptr()),
                PCWSTR(chemin.as_ptr()),
                INSTALLFLAG_FORCE,
                Some(&mut redemarrer),
            )
        }
        .map(|()| redemarrer.as_bool())
        .map_err(|e| format!("Installation du pilote : {e}"))
    };
    if let Err(e) = pose {
        // Pas de périphérique fantôme sans pilote
        // SAFETY: périphérique enregistré ci-dessus.
        unsafe { SetupDiCallClassInstaller(DIF_REMOVE, liste.0, Some(&info)) }
            .map_err(|retrait| format!("{e} ; retrait du périphérique incomplet : {retrait}"))?;
        return Err(e);
    }
    pose
}

// Propriété privée de cette instance PnP, supprimée avec elle. Seul le socle la crée.
const PREMIERE_ACTIVATION: windows::Win32::Foundation::DEVPROPKEY =
    windows::Win32::Foundation::DEVPROPKEY {
        fmtid: windows::core::GUID::from_u128(0x20ddaf8a_8eb6_4bc1_a451_4abe1387ac52),
        pid: 2,
    };

fn premiere_activation_requise(noeud: u32) -> Result<bool, String> {
    use windows::Win32::Devices::{
        DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CR_NO_SUCH_VALUE},
        Properties::{DEVPROP_TYPE_BYTE, DEVPROPTYPE},
    };
    let mut valeur = 0u8;
    let mut taille = 1;
    let mut genre = DEVPROPTYPE(0);
    // SÛRETÉ : le tampon d’un octet et les sorties vivent pendant l’appel.
    let lu = unsafe {
        CM_Get_DevNode_PropertyW(
            noeud,
            &PREMIERE_ACTIVATION,
            &mut genre,
            Some(&mut valeur),
            &mut taille,
            0,
        )
    };
    if lu == CR_NO_SUCH_VALUE {
        return Ok(false);
    }
    if lu != CR_SUCCESS || genre != DEVPROP_TYPE_BYTE || taille != 1 || valeur != 1 {
        return Err(format!(
            "État de première activation du pilote illisible (code {}).",
            lu.0
        ));
    }
    Ok(true)
}

fn marquer_premiere_activation(noeud: u32, requise: bool) -> Result<(), String> {
    use windows::Win32::Devices::{
        DeviceAndDriverInstallation::CM_Set_DevNode_PropertyW,
        Properties::{DEVPROP_TYPE_BYTE, DEVPROP_TYPE_EMPTY},
    };
    let (genre, donnees) = if requise {
        (DEVPROP_TYPE_BYTE, Some([1u8].as_slice()))
    } else {
        (DEVPROP_TYPE_EMPTY, None)
    };
    // SÛRETÉ : propriété privée du seul nœud AccioVDD sélectionné.
    let resultat =
        unsafe { CM_Set_DevNode_PropertyW(noeud, &PREMIERE_ACTIVATION, genre, donnees, 0) };
    if resultat != CR_SUCCESS {
        return Err(format!(
            "Écriture de l’état de première activation : code {}.",
            resultat.0
        ));
    }
    Ok(())
}

fn configurer_pilote_installe(liste: HDEVINFO, info: &mut SP_DEVINFO_DATA) -> Result<(), String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DI_FLAGSEX_INSTALLEDDRIVER, DI_QUIETINSTALL, DIINSTALLDEVICE_FLAGS, DiInstallDevice,
        SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W, SPDIT_COMPATDRIVER,
        SetupDiBuildDriverInfoList, SetupDiDestroyDriverInfoList, SetupDiEnumDriverInfoW,
        SetupDiGetDeviceInstallParamsW, SetupDiSetDeviceInstallParamsW,
    };
    let mut params = SP_DEVINSTALL_PARAMS_W {
        cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
        ..Default::default()
    };
    let mut pilote = SP_DRVINFO_DATA_V2_W {
        cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32,
        ..Default::default()
    };
    let mut redemarrer = BOOL(0);
    // SÛRETÉ : liste et instance sont empruntées ensemble. La sélection est limitée au pilote déjà installé sur cette instance.
    unsafe {
        SetupDiGetDeviceInstallParamsW(liste, Some(info), &mut params)
            .and_then(|()| {
                params.FlagsEx |= DI_FLAGSEX_INSTALLEDDRIVER;
                params.Flags |= DI_QUIETINSTALL;
                SetupDiSetDeviceInstallParamsW(liste, Some(info), &params)
            })
            .and_then(|()| SetupDiBuildDriverInfoList(liste, Some(info), SPDIT_COMPATDRIVER))
            .map_err(|e| format!("Sélection du pilote d’écran installé : {e}"))?;
        let pose = SetupDiEnumDriverInfoW(liste, Some(info), SPDIT_COMPATDRIVER, 0, &mut pilote)
            .and_then(|()| {
                DiInstallDevice(
                    None,
                    liste,
                    info,
                    Some(&pilote),
                    DIINSTALLDEVICE_FLAGS(0),
                    Some(&mut redemarrer),
                )
            });
        let fin = SetupDiDestroyDriverInfoList(liste, Some(info), SPDIT_COMPATDRIVER);
        pose.and(fin)
            .map_err(|e| format!("Configuration du pilote d’écran au premier affichage : {e}"))?;
    }
    if redemarrer.as_bool() {
        return Err("Windows demande un redémarrage pour configurer le pilote d’écran.".into());
    }
    Ok(())
}

/// Une rotation ne doit jamais recréer un écran ni sélectionner un autre adaptateur.
pub(crate) fn inf_ecran_au_repos() -> Result<String, String> {
    let (liste, appareils) = peripheriques_ecran()?;
    let [info] = appareils.as_slice() else {
        return Err("Un seul écran virtuel installé est requis.".into());
    };
    if virtuel_actif()? {
        return Err("L’écran virtuel est encore actif.".into());
    }
    inf_publie(liste.0, info).ok_or_else(|| "Paquet de l’écran virtuel introuvable.".into())
}

/// Installer uniquement sur le périphérique géré, y compris pour revenir à l’INF précédent.
pub(crate) fn remplacer_au_repos(attendu: &str, inf: &Path) -> Result<(), String> {
    let (liste, mut appareils) = peripheriques_ecran()?;
    let [info] = appareils.as_mut_slice() else {
        return Err("L’écran virtuel de cette installation est introuvable.".into());
    };
    if virtuel_actif()?
        || !inf_publie(liste.0, info).is_some_and(|nom| nom.eq_ignore_ascii_case(attendu))
    {
        return Err("Le pilote ou l’état de l’écran a changé pendant la mise à jour.".into());
    }
    if installer_sans_activation(liste.0, info, inf)? {
        return Err("Windows demande un redémarrage pour terminer le changement de pilote.".into());
    }
    Ok(())
}

fn installer_sans_activation(
    liste: HDEVINFO,
    info: &mut SP_DEVINFO_DATA,
    inf: &Path,
) -> Result<bool, String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DI_ENUMSINGLEINF, DI_INSTALLDISABLED, DI_NEEDREBOOT, DI_NEEDRESTART, DI_QUIETINSTALL,
        DIF_INSTALLDEVICE, DIF_SELECTBESTCOMPATDRV, SP_DEVINSTALL_PARAMS_W, SPDIT_COMPATDRIVER,
        SetupDiBuildDriverInfoList, SetupDiDestroyDriverInfoList, SetupDiGetDeviceInstallParamsW,
        SetupDiSetDeviceInstallParamsW,
    };
    let mut parametres = SP_DEVINSTALL_PARAMS_W {
        cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
        ..Default::default()
    };
    let chemin = large(&inf.to_string_lossy());
    if chemin.len() > parametres.DriverPath.len() {
        return Err("Chemin du pilote trop long pour Windows.".into());
    }
    // SÛRETÉ : liste et périphérique créés par SetupAPI, structures dimensionnées correctement.
    unsafe {
        SetupDiGetDeviceInstallParamsW(liste, Some(info), &mut parametres)
            .map_err(|e| format!("Paramètres du pilote : {e}"))?;
        parametres.Flags |= DI_ENUMSINGLEINF | DI_INSTALLDISABLED | DI_QUIETINSTALL;
        parametres.DriverPath[..chemin.len()].copy_from_slice(&chemin);
        SetupDiSetDeviceInstallParamsW(liste, Some(info), &parametres)
            .map_err(|e| format!("Installation désactivée : {e}"))?;
        SetupDiBuildDriverInfoList(liste, Some(info), SPDIT_COMPATDRIVER)
            .map_err(|e| format!("Sélection du paquet : {e}"))?;
    }
    // SÛRETÉ : même liste de compatibilité, libérée après les appels, y compris en cas d'erreur.
    let pose = unsafe {
        SetupDiCallClassInstaller(DIF_SELECTBESTCOMPATDRV, liste, Some(info))
            .and_then(|()| SetupDiCallClassInstaller(DIF_INSTALLDEVICE, liste, Some(info)))
            .and_then(|()| SetupDiGetDeviceInstallParamsW(liste, Some(info), &mut parametres))
    };
    // SÛRETÉ : liste de pilotes construite ci-dessus, libérée une seule fois.
    let liberation = unsafe { SetupDiDestroyDriverInfoList(liste, Some(info), SPDIT_COMPATDRIVER) };
    pose.map_err(|e| format!("Installation du pilote désactivé : {e}"))?;
    // DI_INSTALLDISABLED diffère la configuration UMDF, même si le nœud existait
    // déjà. Le prochain affichage doit terminer la pose, y compris après un retour arrière.
    marquer_premiere_activation(info.DevInst, true)?;
    liberation.map_err(|e| format!("Libération de la liste des pilotes : {e}"))?;
    Ok((parametres.Flags & (DI_NEEDREBOOT | DI_NEEDRESTART)).0 != 0)
}

#[cfg(test)]
pub(crate) fn verifier_activation_differee() -> Result<(), String> {
    let appareils = noeuds()?;
    let [noeud] = appareils.as_slice() else {
        return Err("Un seul périphérique d’écran virtuel est attendu.".into());
    };
    if virtuel_actif()? || !premiere_activation_requise(*noeud)? {
        return Err("La première activation de l’écran n’est pas préparée.".into());
    }
    Ok(())
}

/// Supprime chaque périphérique `Root\AccioVDD` et retire son paquet du magasin de pilotes
pub fn retirer() -> Result<usize, String> {
    retirer_avec(None, true)
}

/// Retire les seuls périphériques de ce paquet ; le magasin est géré par l'installateur.
pub fn retirer_peripheriques_du_paquet(inf: &str) -> Result<usize, String> {
    retirer_avec(Some(inf), false)
}

fn retirer_avec(attendu: Option<&str>, retirer_paquet: bool) -> Result<usize, String> {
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
    let mut peripheriques = Vec::new();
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
        let inf = inf_publie(liste.0, &info);
        if let Some(attendu) = attendu
            && inf
                .as_deref()
                .is_none_or(|nom| !nom.eq_ignore_ascii_case(attendu))
        {
            return Err(
                "Un périphérique d'écran appartient à un autre paquet : retrait refusé.".into(),
            );
        }
        if let Some(inf) = inf
            && !paquets.contains(&inf)
        {
            paquets.push(inf);
        }
        peripheriques.push(info);
    }
    for info in &mut peripheriques {
        // SAFETY: périphérique de la liste.
        unsafe { SetupDiCallClassInstaller(DIF_REMOVE, liste.0, Some(info)) }
            .map_err(|e| format!("suppression du périphérique : {e}"))?;
    }
    for inf in paquets.into_iter().filter(|_| retirer_paquet) {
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
    Ok(peripheriques.len())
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
    // Carte qui rend l'écran virtuel : celle de l'encodeur (portable hybride), relevée par
    // `ecran-etat` ; sans relevé, le pilote prend la carte qui a le plus de mémoire vidéo
    let carte = crate::ecran_session::dossier()
        .ok()
        .and_then(|d| crate::ecran_session::lire_etat_ecran(&d).carte)
        .filter(|c| !c.contains(['<', '>', '&']))
        .unwrap_or_else(|| "default".into());
    let mut xml = String::from("<?xml version='1.0' encoding='utf-8'?>\n<vdd_settings>\n");
    let _ = write!(
        xml,
        "    <monitors>\n        <count>{ecrans}</count>\n    </monitors>\n"
    );
    let _ = write!(
        xml,
        "    <gpu>\n        <friendlyname>{carte}</friendlyname>\n    </gpu>\n"
    );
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
    use super::choisir_frequence;

    #[test]
    fn seule_une_correspondance_exacte_du_mode_permet_de_le_garder() {
        let mode = DEVMODEW {
            dmPelsWidth: 1920,
            dmPelsHeight: 1080,
            dmDisplayFrequency: 120,
            ..Default::default()
        };
        assert!(correspond(&mode, 1920, 1080, 120));
        assert!(!correspond(&mode, 1080, 1920, 120));
        assert!(!correspond(&mode, 1920, 1080, 119));
        assert!(!correspond(&mode, 1920, 1200, 120));
        assert!(!correspond(&mode, 2560, 1080, 120));
    }

    #[test]
    fn frequence_de_l_ecran_du_pc_selon_la_session() {
        // Déjà un multiple : rien ne change
        assert_eq!(choisir_frequence(120, &[60, 120, 144], 120), 120);
        assert_eq!(choisir_frequence(240, &[60, 120, 240], 120), 240);
        assert_eq!(choisir_frequence(119, &[59, 119, 143], 120), 119);
        // 144 Hz pour 120 : 120 proposé, régulier ; le double d'abord s'il existe
        assert_eq!(choisir_frequence(144, &[60, 120, 144], 120), 120);
        assert_eq!(choisir_frequence(144, &[60, 120, 144, 240], 120), 240);
        assert_eq!(choisir_frequence(165, &[60, 120, 165], 60), 120);
        // Écran plus lent que la session : sa plus haute fréquence
        assert_eq!(choisir_frequence(60, &[60, 75], 120), 75);
        // Aucun multiple et écran plus rapide : gardé
        assert_eq!(choisir_frequence(165, &[75, 165], 120), 165);
        assert_eq!(choisir_frequence(144, &[144], 0), 144);
    }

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
    fn delai_maximal() {
        assert_eq!(avec_delai(Duration::from_secs(5), || 7), Some(7));
        let debut = Instant::now();
        let bloque = avec_delai(Duration::from_millis(200), || {
            std::thread::sleep(Duration::from_secs(5));
            7
        });
        assert_eq!(bloque, None);
        assert!(debut.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn liste_de_chaines_terminee_par_deux_zeros() {
        let m = multi_sz("Root\\AccioVDD");
        assert_eq!(&m[m.len() - 2..], &[0, 0]);
        assert_eq!(octets(&m).len(), m.len() * 2);
    }
}
