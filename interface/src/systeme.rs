//! Réglages du système qui changent l'interface : thème clair ou sombre, contraste élevé,
//! « Réduire les animations », barre de titre aux couleurs du foyer. Windows d'abord ;
//! les autres systèmes gardent les valeurs par défaut (sombre, animations).

use crate::contrat::Apparence;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Systeme {
    pub sombre: bool,
    pub contraste: Option<Contraste>,
    pub animations_reduites: bool,
    /// Barre des tâches claire : icône de notification en couleurs claires
    pub barre_claire: bool,
}

/// Couleurs du thème à contraste élevé choisi par l'utilisateur
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contraste {
    pub fond: u32,
    pub texte: u32,
    pub accent: u32,
    pub texte_accent: u32,
    pub inactif: u32,
}

fn couleur(rvb: u32) -> slint::Color {
    slint::Color::from_rgb_u8((rvb >> 16) as u8, (rvb >> 8) as u8, rvb as u8)
}

/// Applique le thème choisi (ou celui de Windows) et le contraste élevé à la palette
pub fn appliquer_apparence(p: &crate::Palette<'_>, choix: Apparence) {
    let sys = lire();
    let apparence = if let Some(c) = sys.contraste {
        p.set_hc_fond(couleur(c.fond));
        p.set_hc_texte(couleur(c.texte));
        p.set_hc_accent(couleur(c.accent));
        p.set_hc_texte_accent(couleur(c.texte_accent));
        p.set_hc_inactif(couleur(c.inactif));
        crate::Apparence::Contraste
    } else {
        let sombre = match choix {
            Apparence::Systeme => sys.sombre,
            Apparence::Sombre => true,
            Apparence::Clair => false,
        };
        if sombre {
            crate::Apparence::Sombre
        } else {
            crate::Apparence::Clair
        }
    };
    if p.get_apparence() != apparence {
        p.set_apparence(apparence);
    }
}

pub fn appliquer_mouvement(m: &crate::Mouvement<'_>) {
    let reduit = lire().animations_reduites;
    if m.get_reduit() != reduit {
        m.set_reduit(reduit);
    }
}

#[cfg(windows)]
pub fn lire() -> Systeme {
    use windows::Win32::Graphics::Gdi::{
        COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        GetSysColor,
    };
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SystemParametersInfoW,
    };

    let personnalisation = |nom: &str| -> Option<u32> {
        registre_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            nom,
        )
    };
    let sombre = personnalisation("AppsUseLightTheme")
        .map(|v| v == 0)
        .unwrap_or(true);
    let barre_claire = personnalisation("SystemUsesLightTheme")
        .map(|v| v != 0)
        .unwrap_or(false);

    let mut hc = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY : structure locale de la bonne taille
    let contraste_actif = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    } && (hc.dwFlags & HCF_HIGHCONTRASTON) == HCF_HIGHCONTRASTON;
    let contraste = contraste_actif.then(|| {
        // COLORREF : 0x00BBGGRR
        let lire = |i| {
            // SAFETY : index de couleur système valide
            let c = unsafe { GetSysColor(i) };
            ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
        };
        Contraste {
            fond: lire(COLOR_WINDOW),
            texte: lire(COLOR_WINDOWTEXT),
            accent: lire(COLOR_HIGHLIGHT),
            texte_accent: lire(COLOR_HIGHLIGHTTEXT),
            inactif: lire(COLOR_GRAYTEXT),
        }
    });

    let mut animations = windows::core::BOOL(1);
    // SAFETY : BOOL local
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut animations as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    Systeme {
        sombre,
        contraste,
        animations_reduites: !animations.as_bool(),
        barre_claire,
    }
}

#[cfg(not(windows))]
pub fn lire() -> Systeme {
    Systeme {
        sombre: true,
        contraste: None,
        animations_reduites: false,
        barre_claire: false,
    }
}

#[cfg(windows)]
pub(crate) fn registre_dword(cle: &str, nom: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;
    let mut valeur = 0u32;
    let mut taille = 4u32;
    // SAFETY : tampon de 4 octets pour une valeur DWORD
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(cle),
            &HSTRING::from(nom),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut valeur as *mut _ as *mut _),
            Some(&mut taille),
        )
    };
    r.is_ok().then_some(valeur)
}

/// Barre de titre de Windows aux couleurs du foyer ; l'installateur perd le bouton Agrandir.
#[cfg(windows)]
pub fn habiller(fenetre: &slint::Window, choix: Apparence, installateur: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Dwm::{
        DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_MAXIMIZEBOX,
    };

    let fenetre_systeme = fenetre.window_handle();
    let Ok(poignee) = fenetre_systeme.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(w) = poignee.as_raw() else {
        return;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    let sys = lire();
    let sombre = match choix {
        Apparence::Systeme => sys.sombre,
        Apparence::Sombre => true,
        Apparence::Clair => false,
    };
    // SAFETY : fenêtre vivante, valeurs de 4 octets
    unsafe {
        let fond = if sys.contraste.is_some() {
            DWMSBT_NONE
        } else {
            DWMSBT_MAINWINDOW
        };
        // Le fond opaque du foyer reste lisible sur les versions sans Mica.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &fond as *const _ as *const _,
            std::mem::size_of_val(&fond) as u32,
        );
        let mode = windows::core::BOOL(sombre as i32);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &mode as *const _ as *const _,
            4,
        );
        if sys.contraste.is_none() {
            // Couleur du foyer (0x00BBGGRR) et du texte
            let (fond, texte) = if sombre {
                (COLORREF(0x0012150F), COLORREF(0x00FFFFFF))
            } else {
                (COLORREF(0x00F7F2F2), COLORREF(0x00000000))
            };
            let _ =
                DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &fond as *const _ as *const _, 4);
            let _ =
                DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &texte as *const _ as *const _, 4);
        }
        if installateur {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_MAXIMIZEBOX.0 as isize));
        }
    }
}

#[cfg(not(windows))]
pub fn habiller(_fenetre: &slint::Window, _choix: Apparence, _installateur: bool) {}

/// Placement initial sur la zone du moniteur, hors barre des tâches.
/// Les coordonnées du bureau virtuel peuvent être négatives.
#[cfg(any(windows, test))]
fn ajuster_axe(debut: i32, fin: i32, min: i32, max: i32) -> Option<(i32, i32)> {
    let taille = fin.checked_sub(debut)?.min(max.checked_sub(min)?);
    if taille <= 0 {
        return None;
    }
    Some((debut.clamp(min, max - taille), taille))
}

#[cfg(windows)]
fn ajuster_ouverture(fenetre: &slint::Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    };

    let handle = fenetre.window_handle();
    let Ok(f) = handle.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(w) = f.as_raw() else {
        return true;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut r = RECT::default();
    // Sûreté : le handle appartient à cette fenêtre, les deux tampons sont initialisés.
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return true;
        }
        let moniteur = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(moniteur, &mut info).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
        let bureau = info.rcWork;
        let Some((x, largeur)) = ajuster_axe(r.left, r.right, bureau.left, bureau.right) else {
            return false;
        };
        let Some((y, hauteur)) = ajuster_axe(r.top, r.bottom, bureau.top, bureau.bottom) else {
            return false;
        };
        if (x, y, x + largeur, y + hauteur) == (r.left, r.top, r.right, r.bottom) {
            return true;
        }
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            largeur,
            hauteur,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests_placement {
    use super::ajuster_axe;
    #[test]
    fn ouverture_sur_un_ecran_etroit_ou_decale() {
        assert_eq!(ajuster_axe(69, 820, 0, 800), Some((49, 751)));
        assert_eq!(ajuster_axe(45, 645, 0, 560), Some((0, 560)));
        assert_eq!(ajuster_axe(-2040, -1040, -1920, 0), Some((-1920, 1000)));
        assert_eq!(ajuster_axe(80, 890, 48, 1200), Some((80, 810)));
        assert_eq!(ajuster_axe(0, 0, 0, 800), None);
    }
}

macro_rules! suivre {
    ($nom:ident, $type:ty, $installateur:expr) => {
        /// Applique tout de suite puis toutes les 2 s le thème, le contraste et les animations de Windows
        /// (aucun message de Windows n'arrive jusqu'à Slint pour ces changements).
        pub fn $nom(f: &$type, choix: impl Fn() -> Apparence + 'static) -> slint::Timer {
            use slint::ComponentHandle;
            let faible = f.as_weak();
            #[cfg(windows)]
            let placer = std::cell::Cell::new(true);
            let appliquer = move || {
                if let Some(f) = faible.upgrade() {
                    let a = choix();
                    appliquer_apparence(&f.global::<crate::Palette>(), a);
                    appliquer_mouvement(&f.global::<crate::Mouvement>());
                    habiller(f.window(), a, $installateur);
                    #[cfg(windows)]
                    if placer.get() && ajuster_ouverture(f.window()) {
                        placer.set(false);
                    }
                }
            };
            appliquer();
            let t = slint::Timer::default();
            t.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_secs(2),
                appliquer,
            );
            t
        }
    };
}
suivre!(suivre_principale, crate::FenetrePrincipale, false);
suivre!(suivre_installateur, crate::FenetreInstallateur, true);
