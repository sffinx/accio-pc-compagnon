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
        {
            // Couleur du foyer (0x00BBGGRR). En contraste élevé, rendre les couleurs à Windows.
            let (fond, texte) = if sys.contraste.is_some() {
                (COLORREF(u32::MAX), COLORREF(u32::MAX))
            } else if sombre {
                (COLORREF(0x001C2018), COLORREF(0x00FFFFFF))
            } else {
                (COLORREF(0x00F8F9F8), COLORREF(0x00000000))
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

/// Centrer dès la création. Déplacer une fenêtre déjà peinte hors du bureau
/// peut laisser une partie du rendu logiciel invisible jusqu’au prochain redimensionnement.
#[cfg(any(windows, test))]
fn centrer(min: i32, max: i32, taille: i32, cadre: i32) -> Option<(i32, u32)> {
    let disponible = max.checked_sub(min)?.checked_sub(cadre)?;
    let choisi = taille.min(disponible);
    if choisi <= 0 || cadre < 0 {
        return None;
    }
    Some((min + (disponible - choisi) / 2, choisi as u32))
}

#[cfg(windows)]
pub fn placer(fenetre: &slint::Window, installateur: bool) {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };
    let mut point = POINT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dx, mut dy) = (0, 0);
    let mut cadre = RECT::default();
    // Sûreté : tous les tampons sont initialisés et le moniteur est choisi par Windows.
    unsafe {
        if GetCursorPos(&mut point).is_err() {
            return;
        }
        let ecran = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(ecran, &mut info).as_bool()
            || GetDpiForMonitor(ecran, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err()
            || AdjustWindowRectExForDpi(
                &mut cadre,
                WS_OVERLAPPEDWINDOW,
                false,
                WINDOW_EX_STYLE::default(),
                dx,
            )
            .is_err()
        {
            return;
        }
    }
    let zone = info.rcWork;
    // Dimensions préférées des deux fenêtres Slint, exprimées en pixels logiques.
    let (l, h) = if installateur { (600, 440) } else { (960, 600) };
    let Some((x, largeur)) = centrer(
        zone.left,
        zone.right,
        (l * dx / 96) as i32,
        cadre.right - cadre.left,
    ) else {
        return;
    };
    let Some((y, hauteur)) = centrer(
        zone.top,
        zone.bottom,
        (h * dy / 96) as i32,
        cadre.bottom - cadre.top,
    ) else {
        return;
    };
    fenetre.set_position(slint::PhysicalPosition::new(x, y));
    fenetre.set_size(slint::PhysicalSize::new(largeur, hauteur));
}

#[cfg(not(windows))]
pub fn placer(_fenetre: &slint::Window, _installateur: bool) {}

#[cfg(test)]
mod tests_placement {
    use super::centrer;
    #[test]
    fn ouverture_sur_un_ecran_etroit_ou_decale() {
        assert_eq!(centrer(0, 1024, 960, 16), Some((24, 960)));
        assert_eq!(centrer(0, 720, 600, 39), Some((40, 600)));
        assert_eq!(centrer(-1920, 0, 960, 16), Some((-1448, 960)));
        assert_eq!(centrer(32, 800, 960, 16), Some((32, 752)));
        assert_eq!(centrer(0, 0, 600, 39), None);
    }
}

macro_rules! suivre {
    ($nom:ident, $type:ty, $installateur:expr) => {
        /// Applique tout de suite puis toutes les 2 s le thème, le contraste et les animations de Windows
        /// (aucun message de Windows n'arrive jusqu'à Slint pour ces changements).
        pub fn $nom(f: &$type, choix: impl Fn() -> Apparence + 'static) -> slint::Timer {
            use slint::ComponentHandle;
            #[cfg(windows)]
            {
                use slint::winit_030::{
                    EventResult, WinitWindowAccessor, winit::event::WindowEvent,
                };
                let vue = f.as_weak();
                let reduite = std::cell::Cell::new(false);
                let premiere_image = std::cell::Cell::new(true);
                f.window().on_winit_window_event(move |fenetre, evenement| {
                    let Some(vue) = vue.upgrade() else {
                        return EventResult::Propagate;
                    };
                    let palette = vue.global::<crate::Palette>();
                    match evenement {
                        // La poignée native peut encore être absente au premier show().
                        WindowEvent::RedrawRequested if premiere_image.replace(false) => {
                            let apparence = match palette.get_apparence() {
                                crate::Apparence::Clair => Apparence::Clair,
                                crate::Apparence::Sombre => Apparence::Sombre,
                                crate::Apparence::Contraste => Apparence::Systeme,
                            };
                            habiller(fenetre, apparence, $installateur);
                        }
                        WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                            palette.set_navigation_clavier(true);
                        }
                        WindowEvent::MouseInput { .. } | WindowEvent::Touch(_) => {
                            palette.set_navigation_clavier(false);
                        }
                        _ => {}
                    }
                    // Ne pas reconstruire le fond à chaque pixel d’un redimensionnement.
                    let restaurer = match evenement {
                        WindowEvent::Resized(taille) if taille.width == 0 || taille.height == 0 => {
                            reduite.set(true);
                            false
                        }
                        WindowEvent::Resized(_) => reduite.replace(false),
                        WindowEvent::Focused(true) | WindowEvent::Occluded(false) => true,
                        _ => false,
                    };
                    if restaurer {
                        vue.set_nouvelle_surface(!vue.get_nouvelle_surface());
                        fenetre.request_redraw();
                    }
                    EventResult::Propagate
                });
            }
            let faible = f.as_weak();
            let derniere = std::cell::Cell::new(None);
            let appliquer = move || {
                if let Some(f) = faible.upgrade() {
                    let a = choix();
                    appliquer_apparence(&f.global::<crate::Palette>(), a);
                    appliquer_mouvement(&f.global::<crate::Mouvement>());
                    let theme = f.global::<crate::Palette>().get_apparence();
                    if derniere
                        .replace(Some(theme))
                        .is_some_and(|ancienne| ancienne != theme)
                    {
                        habiller(f.window(), a, $installateur);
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
