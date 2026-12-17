//! Icône de notification, détenue par le fil de la fenêtre.
use crate::contrat::EtatPc;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::{Shell::*, WindowsAndMessaging::*};
use windows::core::{PCWSTR, w};

const MESSAGE: u32 = WM_APP + 0x421;
const ID: usize = 0xacc1;
thread_local! {
    static RECREER: Cell<bool> = const {Cell::new(false)};
    static MASQUABLE: Cell<bool> = const {Cell::new(false)};
    static REGLAGES: Cell<bool> = const {Cell::new(false)};
    static ASSOCIATION: Cell<bool> = const { Cell::new(false) };
    static PAUSE: Cell<Option<bool>> = const { Cell::new(None) };
    static STATUT: Cell<(EtatPc, bool)> = const { Cell::new((EtatPc::Demarrage,false)) };
}

pub struct Icone {
    hwnd: HWND,
    visible: bool,
    apparence: Option<(EtatPc, bool, bool)>,
}

fn image(etat: EtatPc, clair: bool) -> &'static [u8] {
    macro_rules! images {
        ($nom:literal) => {
            if clair {
                include_bytes!(concat!("../ressources/notification/", $nom, "-clair.ico"))
            } else {
                include_bytes!(concat!("../ressources/notification/", $nom, ".ico"))
            }
        };
    }
    match etat {
        EtatPc::Pret => images!("pret"),
        EtatPc::Session => images!("session"),
        EtatPc::Pause => images!("pause"),
        _ => images!("probleme"),
    }
}

// Le paquet d'icônes du projet ne contient que des PNG. Choisir la taille la plus proche.
fn png(ico: &[u8], taille: i32) -> Option<&[u8]> {
    let count = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    let entree = ico
        .get(6..6 + count * 16)?
        .chunks_exact(16)
        .min_by_key(|e| (i32::from(e[0]) - taille).abs())?;
    let debut = u32::from_le_bytes(entree[12..16].try_into().ok()?) as usize;
    let longueur = u32::from_le_bytes(entree[8..12].try_into().ok()?) as usize;
    ico.get(debut..debut.checked_add(longueur)?)
}

impl Icone {
    pub fn nouvelle(f: &slint::Window) -> Result<Self, String> {
        let handle = f.window_handle();
        let RawWindowHandle::Win32(w) = handle.window_handle().map_err(|e| e.to_string())?.as_raw()
        else {
            return Err("Fenêtre Windows requise.".into());
        };
        let hwnd = HWND(w.hwnd.get() as *mut _);
        // SÛRETÉ : la sous-classe est installée et enlevée sur le fil de la fenêtre.
        unsafe {
            let restauration = RegisterWindowMessageW(w!("TaskbarCreated"));
            if restauration == 0
                || !SetWindowSubclass(hwnd, Some(message), ID, restauration as usize).as_bool()
            {
                return Err("Zone de notification inaccessible.".into());
            }
        }
        Ok(Self {
            hwnd,
            visible: false,
            apparence: None,
        })
    }

    fn donnees(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ID as u32,
            ..Default::default()
        }
    }

    pub fn masquer(&self) {
        if self.visible {
            // SÛRETÉ : le HWND appartient à l’interface et reste joignable par l’icône.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn masquee(&self) -> bool {
        // SÛRETÉ : le HWND reste celui du bureau sur le fil de la fenêtre.
        unsafe { IsIconic(self.hwnd).as_bool() || !IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn ouvrir(&self) {
        // SÛRETÉ : le raccourci demande de réafficher la fenêtre de ce fil.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn retablir_si_masquee(&self) {
        // SÛRETÉ : même fil que la fenêtre, sans prendre le premier plan.
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn demande_association(&self) -> bool {
        ASSOCIATION.replace(false)
    }

    pub fn demande_pause(&self) -> Option<bool> {
        PAUSE.replace(None)
    }

    pub fn demande_reglages(&self) -> bool {
        REGLAGES.with(|r| r.replace(false))
    }
    pub fn afficher(&mut self, etat: EtatPc, obligatoire: bool, actif: bool) -> Result<(), String> {
        STATUT.set((etat, obligatoire));
        let clair = crate::systeme::lire().barre_claire;
        MASQUABLE.set(false);
        if RECREER.with(|r| r.replace(false)) {
            self.visible = false;
            self.apparence = None;
        }
        if !actif {
            if self.visible {
                self.retirer();
            }
            return Ok(());
        }
        if self.apparence == Some((etat, clair, obligatoire)) {
            MASQUABLE.set(self.visible && !obligatoire);
            return Ok(());
        }
        let mut d = self.donnees();
        d.uCallbackMessage = MESSAGE;
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        let texte = if obligatoire {
            "Mise à jour nécessaire"
        } else {
            match etat {
                EtatPc::Session => "En session",
                EtatPc::Pret => "Prêt",
                EtatPc::Pause => "En pause",
                EtatPc::Demarrage => "Démarrage",
                _ => "Indisponible",
            }
        };
        for (c, v) in d
            .szTip
            .iter_mut()
            .zip(format!("Accio PC · {texte}").encode_utf16())
        {
            *c = v;
        }
        // SÛRETÉ : image embarquée, HICON temporaire copié par le shell, HWND vivant.
        unsafe {
            let t = GetSystemMetrics(SM_CXSMICON);
            let donnees = png(
                image(
                    if obligatoire {
                        EtatPc::Indisponible
                    } else {
                        etat
                    },
                    clair,
                ),
                t,
            )
            .ok_or("Icône illisible.")?;
            d.hIcon = CreateIconFromResourceEx(donnees, true, 0x00030000, t, t, LR_DEFAULTCOLOR)
                .map_err(|e| e.to_string())?;
            let ok =
                Shell_NotifyIconW(if self.visible { NIM_MODIFY } else { NIM_ADD }, &d).as_bool();
            let _ = DestroyIcon(d.hIcon);
            if !ok {
                return Err("Icône de notification indisponible.".into());
            }
        }
        self.visible = true;
        MASQUABLE.set(!obligatoire);
        self.apparence = Some((etat, clair, obligatoire));
        Ok(())
    }

    fn retirer(&mut self) {
        // SÛRETÉ : seul le couple HWND et ID du compagnon est ciblé.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.donnees());
        }
        self.visible = false;
        self.apparence = None;
    }
}

impl Drop for Icone {
    fn drop(&mut self) {
        if self.visible {
            self.retirer();
        }
        // SÛRETÉ : même fil et identifiant que lors de la création.
        unsafe {
            let _ = RemoveWindowSubclass(self.hwnd, Some(message), ID);
        }
    }
}

unsafe extern "system" fn message(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    recreation: usize,
) -> LRESULT {
    if msg == recreation as u32 {
        RECREER.with(|r| r.set(true));
    }
    // SÛRETÉ : procédure installée sur ce HWND. Aucun pointeur de message n'est déréférencé.
    unsafe {
        if msg == WM_CLOSE && MASQUABLE.get() {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return LRESULT(0);
        }
        if msg == MESSAGE && w.0 == ID {
            let choix = match l.0 as u32 {
                WM_LBUTTONUP => 1,
                WM_RBUTTONUP => {
                    let Ok(menu) = CreatePopupMenu() else {
                        return LRESULT(0);
                    };
                    let (etat, bloque) = STATUT.get();
                    let titre = match etat {
                        _ if bloque => w!("Mise à jour nécessaire"),
                        EtatPc::Pret => w!("Prêt"),
                        EtatPc::Session => w!("En session"),
                        EtatPc::Pause => w!("En pause"),
                        EtatPc::Demarrage => w!("Démarrage"),
                        _ => w!("Indisponible"),
                    };
                    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, titre);
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Ouvrir Accio PC"));
                    if !bloque {
                        if etat == EtatPc::Pret {
                            let _ = AppendMenuW(menu, MF_STRING, 4, w!("Associer un appareil"));
                        }
                        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Réglages"));
                        if matches!(etat, EtatPc::Pret | EtatPc::Pause) {
                            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                            if etat == EtatPc::Pause {
                                let _ = AppendMenuW(menu, MF_STRING, 6, w!("Reprendre"));
                            } else {
                                let _ = AppendMenuW(menu, MF_STRING, 5, w!("Mettre en pause"));
                            }
                        }
                    }
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, 3, w!("Quitter"));
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = SetForegroundWindow(hwnd);
                    let choix = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        p.x,
                        p.y,
                        None,
                        hwnd,
                        None,
                    )
                    .0;
                    let _ = DestroyMenu(menu);
                    choix
                }
                _ => 0,
            };
            if choix == 1 || choix == 2 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                if choix == 2 {
                    REGLAGES.with(|r| r.set(true));
                }
            }
            if choix == 4 {
                ASSOCIATION.set(true);
            }
            if matches!(choix, 5 | 6) {
                PAUSE.set(Some(choix == 5));
            }
            if choix == 3 {
                let _ = slint::quit_event_loop();
            }
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chaque_taille_existe_dans_les_deux_themes() {
        for etat in [
            EtatPc::Pret,
            EtatPc::Session,
            EtatPc::Pause,
            EtatPc::Indisponible,
        ] {
            for clair in [false, true] {
                for taille in [16i32, 20, 24, 32, 40, 48, 64] {
                    let contenu = png(image(etat, clair), taille).expect("PNG");
                    assert_eq!(&contenu[16..20], &taille.to_be_bytes());
                    assert_eq!(&contenu[20..24], &taille.to_be_bytes());
                }
            }
        }
    }
}
