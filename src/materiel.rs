//! Matériel utile au streaming : cartes graphiques et leur encodeur vidéo, écrans, version de
//! Windows. Sert aux réglages par défaut, à l'installateur (Windows 11 exigé) et aux rapports.

use std::fmt;

use serde::Serialize;

/// Fabricant d'une carte graphique, d'après son identifiant PCI
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fabricant {
    Nvidia,
    Amd,
    Intel,
    Autre,
}

impl Fabricant {
    pub fn depuis_id_pci(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            _ => Self::Autre,
        }
    }

    /// Encodeur matériel attendu pour ce fabricant. C'est une présomption : seul le moteur de
    /// streaming, en l'ouvrant, sait s'il fonctionne (carte trop ancienne, pilote absent).
    pub fn encodeur_attendu(self) -> Option<&'static str> {
        match self {
            Self::Nvidia => Some("NVENC"),
            Self::Amd => Some("AMF"),
            Self::Intel => Some("Quick Sync"),
            Self::Autre => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Carte {
    pub nom: String,
    pub fabricant: Fabricant,
    pub memoire_video_mo: u64,
    pub encodeur_attendu: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Ecran {
    /// Nom donné par Windows, par exemple `\\.\DISPLAY1`
    pub nom_systeme: String,
    /// Index de la carte qui l'affiche, dans `Materiel::cartes`
    pub carte: usize,
    pub largeur: u32,
    pub hauteur: u32,
    pub frequence_hz: u32,
    pub echelle_pourcent: u32,
    pub principal: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct VersionWindows {
    pub majeure: u32,
    pub mineure: u32,
    pub build: u32,
}

impl VersionWindows {
    /// Windows 11 garde le numéro 10.0 : il se reconnaît à son build, 22000 ou plus
    pub fn est_windows_11(self) -> bool {
        self.majeure > 10 || (self.majeure == 10 && self.build >= 22000)
    }
}

#[derive(Debug, Serialize)]
pub struct Materiel {
    pub windows: VersionWindows,
    pub windows_11: bool,
    pub cartes: Vec<Carte>,
    pub ecrans: Vec<Ecran>,
}

impl Materiel {
    /// Carte qui encode le flux et rend l'écran virtuel : les deux doivent être la même, sinon
    /// chaque image passe d'une carte à l'autre (portable hybride : carte intégrée et carte
    /// dédiée). Celle qui a un encodeur connu et le plus de mémoire vidéo dédiée, comme le choix
    /// par défaut du pilote d'écran ; à égalité NVIDIA, puis AMD, puis Intel. Son nom (description
    /// DXGI) va au pilote (`<gpu><friendlyname>`) et au moteur (`adapter_name`).
    pub fn carte_encodeur(&self) -> Option<&Carte> {
        let rang = |f: Fabricant| match f {
            Fabricant::Nvidia => 0,
            Fabricant::Amd => 1,
            Fabricant::Intel => 2,
            Fabricant::Autre => 3,
        };
        self.cartes
            .iter()
            .filter(|c| c.encodeur_attendu.is_some())
            .min_by_key(|c| (std::cmp::Reverse(c.memoire_video_mo), rang(c.fabricant)))
    }
}

impl fmt::Display for Materiel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let nom = if self.windows_11 {
            "Windows 11"
        } else {
            "Windows"
        };
        writeln!(f, "{nom} (build {})", self.windows.build)?;
        if self.cartes.is_empty() {
            writeln!(f, "Carte graphique : aucune (rendu logiciel)")?;
        }
        for carte in &self.cartes {
            let encodeur = carte
                .encodeur_attendu
                .unwrap_or("aucun encodeur matériel connu");
            writeln!(
                f,
                "Carte graphique : {}, {}, {encodeur}",
                carte.nom,
                taille_memoire(carte.memoire_video_mo)
            )?;
        }
        for (i, ecran) in self.ecrans.iter().enumerate() {
            let principal = if ecran.principal { " (principal)" } else { "" };
            writeln!(
                f,
                "Écran {}{principal} : {} × {}, {} Hz, {} %",
                i + 1,
                ecran.largeur,
                ecran.hauteur,
                ecran.frequence_hz,
                ecran.echelle_pourcent
            )?;
        }
        Ok(())
    }
}

fn taille_memoire(mo: u64) -> String {
    if mo >= 1024 {
        let go = mo as f64 / 1024.0;
        if (go - go.round()).abs() < 0.25 {
            format!("{} Go", go.round() as u64)
        } else {
            format!("{go:.1} Go").replace('.', ",")
        }
    } else {
        format!("{mo} Mo")
    }
}

#[cfg(windows)]
pub fn detecter() -> Result<Materiel, String> {
    windows_impl::detecter()
}

#[cfg(not(windows))]
pub fn detecter() -> Result<Materiel, String> {
    Err("prévu pour Windows seulement".into())
}

#[cfg(windows)]
pub use windows_impl::version_windows;

/// Appels au système (DXGI, GDI, ntdll) : `unsafe` limité aux appels eux-mêmes
#[cfg(windows)]
mod windows_impl {
    use super::{Carte, Ecran, Fabricant, Materiel, VersionWindows};
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1,
        IDXGIFactory1,
    };
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
        SetProcessDpiAwarenessContext,
    };
    use windows::core::PCWSTR;

    pub fn detecter() -> Result<Materiel, String> {
        // Définitions et échelles réelles des écrans, pas les valeurs « virtualisées » à 96 ppp.
        // Échoue sans dommage si le processus a déjà choisi (manifeste) : on garde ce choix.
        // SAFETY: appel sans pointeur, sur le processus courant.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        // SAFETY: fabrique DXGI créée et libérée par le type COM de `windows`.
        let fabrique: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.map_err(|e| format!("DXGI : {e}"))?;
        let mut cartes = Vec::new();
        let mut ecrans = Vec::new();
        // Une même carte peut revenir plusieurs fois, sans écran et sous d'autres LUID : les
        // pilotes d'écran virtuel (IddCx) créent des adaptateurs qui rendent par elle. Même
        // modèle PCI = même carte pour le streaming (même encodeur).
        let mut modeles: Vec<(u32, u32, u32, u32)> = Vec::new();
        for i in 0.. {
            // SAFETY: index lu jusqu'à DXGI_ERROR_NOT_FOUND, interface COM gérée par `windows`.
            let carte: IDXGIAdapter1 = match unsafe { fabrique.EnumAdapters1(i) } {
                Ok(c) => c,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(format!("carte graphique {i} : {e}")),
            };
            // SAFETY: structure remplie par le système.
            let desc =
                unsafe { carte.GetDesc1() }.map_err(|e| format!("carte graphique {i} : {e}"))?;
            // Rendu logiciel de Microsoft : pas une carte, aucun encodeur
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let modele = (desc.VendorId, desc.DeviceId, desc.SubSysId, desc.Revision);
            let index = match modeles.iter().position(|m| *m == modele) {
                Some(deja) => deja,
                None => {
                    let fabricant = Fabricant::depuis_id_pci(desc.VendorId);
                    modeles.push(modele);
                    cartes.push(Carte {
                        nom: texte_utf16(&desc.Description),
                        fabricant,
                        memoire_video_mo: desc.DedicatedVideoMemory as u64 / (1024 * 1024),
                        encodeur_attendu: fabricant.encodeur_attendu(),
                    });
                    cartes.len() - 1
                }
            };
            for j in 0.. {
                // SAFETY: comme pour les cartes.
                let sortie = match unsafe { carte.EnumOutputs(j) } {
                    Ok(s) => s,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    // Hors d'une session ouverte (service en session 0), les écrans ne se
                    // lisent pas (DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, constaté le
                    // 2026-12-03) : les cartes restent connues
                    Err(_) => break,
                };
                // SAFETY: structure remplie par le système.
                let od = unsafe { sortie.GetDesc() }.map_err(|e| format!("écran {j} : {e}"))?;
                if !od.AttachedToDesktop.as_bool() {
                    continue;
                }
                let mut mode = DEVMODEW {
                    dmSize: size_of::<DEVMODEW>() as u16,
                    ..Default::default()
                };
                // SAFETY: nom terminé par un zéro (tableau de 32 caractères de DXGI), `mode` à la bonne taille.
                let mode_lu = unsafe {
                    EnumDisplaySettingsW(
                        PCWSTR(od.DeviceName.as_ptr()),
                        ENUM_CURRENT_SETTINGS,
                        &mut mode,
                    )
                }
                .as_bool();
                let (mut ppp_x, mut ppp_y) = (96u32, 96u32);
                // SAFETY: moniteur donné par DXGI, sorties écrites dans des variables locales.
                let ppp_lu = unsafe {
                    GetDpiForMonitor(od.Monitor, MDT_EFFECTIVE_DPI, &mut ppp_x, &mut ppp_y)
                }
                .is_ok();
                let r = od.DesktopCoordinates;
                ecrans.push(Ecran {
                    nom_systeme: texte_utf16(&od.DeviceName),
                    carte: index,
                    largeur: if mode_lu {
                        mode.dmPelsWidth
                    } else {
                        (r.right - r.left) as u32
                    },
                    hauteur: if mode_lu {
                        mode.dmPelsHeight
                    } else {
                        (r.bottom - r.top) as u32
                    },
                    frequence_hz: if mode_lu { mode.dmDisplayFrequency } else { 0 },
                    echelle_pourcent: if ppp_lu { ppp_x * 100 / 96 } else { 100 },
                    principal: r.left == 0 && r.top == 0,
                });
            }
        }
        let windows = version_windows()?;
        Ok(Materiel {
            windows,
            windows_11: windows.est_windows_11(),
            cartes,
            ecrans,
        })
    }

    /// La vraie version : `GetVersionEx` ment aux programmes sans manifeste de compatibilité
    pub fn version_windows() -> Result<VersionWindows, String> {
        let mut v = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: structure à la taille annoncée dans son premier champ.
        let statut = unsafe { RtlGetVersion(&mut v) };
        if statut.is_err() {
            return Err(format!("version de Windows : {statut:?}"));
        }
        Ok(VersionWindows {
            majeure: v.dwMajorVersion,
            mineure: v.dwMinorVersion,
            build: v.dwBuildNumber,
        })
    }

    fn texte_utf16(tampon: &[u16]) -> String {
        let fin = tampon.iter().position(|&c| c == 0).unwrap_or(tampon.len());
        String::from_utf16_lossy(&tampon[..fin]).trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carte_de_l_encodeur_sur_un_portable_hybride() {
        let carte = |nom: &str, fabricant: Fabricant, memoire_video_mo: u64| Carte {
            nom: nom.into(),
            fabricant,
            memoire_video_mo,
            encodeur_attendu: fabricant.encodeur_attendu(),
        };
        let m = |cartes: Vec<Carte>| Materiel {
            windows: VersionWindows {
                majeure: 10,
                mineure: 0,
                build: 26100,
            },
            windows_11: true,
            cartes,
            ecrans: Vec::new(),
        };
        let hybride = m(vec![
            carte("Intel(R) Iris(R) Xe Graphics", Fabricant::Intel, 128),
            carte(
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                Fabricant::Nvidia,
                8188,
            ),
        ]);
        assert_eq!(
            hybride.carte_encodeur().map(|c| c.nom.as_str()),
            Some("NVIDIA GeForce RTX 4060 Laptop GPU")
        );
        let amd = m(vec![
            carte("AMD Radeon(TM) Graphics", Fabricant::Amd, 512),
            carte("Carte inconnue", Fabricant::Autre, 16384),
        ]);
        assert_eq!(
            amd.carte_encodeur().map(|c| c.nom.as_str()),
            Some("AMD Radeon(TM) Graphics")
        );
        assert!(
            m(vec![carte("Rendu", Fabricant::Autre, 0)])
                .carte_encodeur()
                .is_none()
        );
    }

    #[test]
    fn fabricants_et_encodeurs() {
        assert_eq!(Fabricant::depuis_id_pci(0x10DE), Fabricant::Nvidia);
        assert_eq!(Fabricant::depuis_id_pci(0x1002), Fabricant::Amd);
        assert_eq!(Fabricant::depuis_id_pci(0x8086), Fabricant::Intel);
        assert_eq!(Fabricant::depuis_id_pci(0x1414), Fabricant::Autre);
        assert_eq!(Fabricant::Nvidia.encodeur_attendu(), Some("NVENC"));
        assert_eq!(Fabricant::Autre.encodeur_attendu(), None);
    }

    #[test]
    fn windows_11_par_le_build() {
        let v = |build| VersionWindows {
            majeure: 10,
            mineure: 0,
            build,
        };
        assert!(!v(19045).est_windows_11());
        assert!(v(22000).est_windows_11());
        assert!(v(26300).est_windows_11());
    }

    #[test]
    fn memoire_lisible() {
        assert_eq!(taille_memoire(8192), "8 Go");
        assert_eq!(taille_memoire(1536), "1,5 Go");
        assert_eq!(taille_memoire(512), "512 Mo");
    }

    /// Sur une machine sans carte graphique (GitHub Actions), la détection réussit quand même
    #[cfg(windows)]
    #[test]
    fn detection_sur_cette_machine() {
        let m = detecter().expect("détection");
        assert!(m.windows.build > 0);
        for e in &m.ecrans {
            assert!(e.carte < m.cartes.len());
        }
    }
}
