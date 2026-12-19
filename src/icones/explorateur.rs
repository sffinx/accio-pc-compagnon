//! Vue du Bureau dans l’Explorateur du compte interactif. Les PIDL ne quittent
//! jamais cette vue. Une restauration utilise les PIDL fraîchement énumérés.
use super::{Bureau, Grille, Position};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::POINT,
    System::{
        Com::{
            CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IServiceProvider,
        },
        Variant::VARIANT,
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        Shell::{
            Common::ITEMIDLIST, FOLDERVIEWMODE, FWF_AUTOARRANGE, FWF_SNAPTOGRID, IFolderView2,
            IShellBrowser, IShellWindows, SHGetNameFromIDList, SID_STopLevelBrowser,
            SIGDN_DESKTOPABSOLUTEPARSING, SVGIO_ALLVIEW, SVSI_POSITIONITEM, SWC_DESKTOP,
            SWFO_NEEDDISPATCH, ShellWindows,
        },
    },
};
use windows::core::Interface;

pub(super) fn avec_bureau<T>(action: impl FnOnce(&Vue) -> Result<T, String>) -> Result<T, String> {
    // SAFETY: ce thread initialise COM en STA, libère la vue avant COM et rétablit ses DPI.
    unsafe {
        let ancien = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if ancien.0.is_null() {
            return Err("Échelle du bureau indisponible".into());
        }
        let resultat = CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(erreur)
            .and_then(|_| {
                let r = Vue::ouvrir().map_err(erreur).and_then(|vue| action(&vue));
                CoUninitialize();
                r
            });
        SetThreadDpiAwarenessContext(ancien);
        resultat
    }
}

fn erreur(e: windows::core::Error) -> String {
    format!("Explorateur Windows ({:#x})", e.code().0)
}

struct Element(*mut ITEMIDLIST);
impl Drop for Element {
    fn drop(&mut self) {
        // SAFETY: allocation unique rendue par IFolderView::Item.
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

pub(super) struct Vue(IFolderView2);
// Premier sondage à la cadence usuelle du bureau. Ce délai ne vaut jamais
// confirmation : le pas, la taille et les positions sont relus dans le Shell.
pub(super) const RAFRAICHISSEMENT: Duration = Duration::from_micros(1_000_000 / 60);
pub(super) struct Releve {
    pub bureau: Bureau,
    elements: BTreeMap<String, Element>,
}

impl Vue {
    // Deux mesures identiques de l’ancienne taille ne prouvent pas la fin
    // d’un redimensionnement. Attendre la valeur demandée, avec le même
    // budget que la lecture lente et un espacement croissant si nécessaire.
    pub(super) fn grille_session(&self, taille: Option<i32>) -> Result<Grille, String> {
        self.attendre_grille(taille, RAFRAICHISSEMENT)
    }

    // Au retour, le Shell reconstruit parfois toutes les sorties. Conserver
    // l’intervalle long tant que les écrans d’origine ne sont pas confirmés.
    pub(super) fn grille_stable(&self) -> Result<Grille, String> {
        self.attendre_grille(None, Duration::from_millis(100))
    }

    fn attendre_grille(
        &self,
        taille: Option<i32>,
        mut intervalle: Duration,
    ) -> Result<Grille, String> {
        let debut = Instant::now();
        let mut precedent = self.grille().map_err(erreur)?;
        loop {
            std::thread::sleep(intervalle);
            let g = self.grille().map_err(erreur)?;
            if g == precedent && taille.is_none_or(|t| t == g.taille) {
                return Ok(g);
            }
            if debut.elapsed() >= Duration::from_millis(500) {
                return Err("Grille du bureau instable".into());
            }
            precedent = g;
            intervalle = (intervalle * 2).min(Duration::from_millis(100));
        }
    }

    pub(super) fn redimensionner(&self, taille: i32) -> Result<(), String> {
        let grille = self.grille().map_err(erreur)?;
        if grille.automatique || grille.mode != 1 || !(16..=256).contains(&taille) {
            return Err("Taille des icônes non modifiable dans cette vue".into());
        }
        // SAFETY: même mode d’affichage, taille en pixels vérifiée.
        unsafe {
            self.0
                .SetViewModeAndIconSize(FOLDERVIEWMODE(grille.mode), taille)
        }
        .map_err(erreur)
    }

    fn ouvrir() -> windows::core::Result<Self> {
        // SAFETY: COM est initialisé. Les VARIANT et la sortie restent valides durant l’appel.
        unsafe {
            let fenetres: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut handle = 0;
            let bureau = VARIANT::from(0i32);
            let fenetre = fenetres.FindWindowSW(
                &bureau,
                &VARIANT::default(),
                SWC_DESKTOP,
                &mut handle,
                SWFO_NEEDDISPATCH,
            )?;
            let services: IServiceProvider = fenetre.cast()?;
            let navigateur: IShellBrowser = services.QueryService(&SID_STopLevelBrowser)?;
            Ok(Self(navigateur.QueryActiveShellView()?.cast()?))
        }
    }

    fn grille(&self) -> windows::core::Result<Grille> {
        let mut mode = FOLDERVIEWMODE::default();
        let mut taille = 0;
        let mut espace = POINT::default();
        // SAFETY: sorties dans des variables locales. Aucun réglage de la vue n’est changé.
        unsafe {
            let options = self.0.GetCurrentFolderFlags()?;
            self.0.GetSpacing(&mut espace)?;
            self.0.GetViewModeAndIconSize(&mut mode, &mut taille)?;
            Ok(Grille {
                automatique: options & FWF_AUTOARRANGE.0 as u32 != 0,
                alignee: options & FWF_SNAPTOGRID.0 as u32 != 0,
                mode: mode.0,
                taille,
                pas: [espace.x, espace.y],
            })
        }
    }

    pub fn lire(&self) -> Result<Releve, String> {
        let ecrans = crate::ecran_virtuel::ecrans_du_bureau()?;
        let grille = self.grille().map_err(erreur)?;
        let mut elements = BTreeMap::new();
        let mut positions = BTreeMap::new();
        // SAFETY: la vue du Bureau a pour racine le dossier Shell du Bureau.
        // Chaque PIDL enfant y est donc aussi absolu, y compris pour la Corbeille.
        unsafe {
            let nombre = self.0.ItemCount(SVGIO_ALLVIEW).map_err(erreur)?;
            for i in 0..nombre {
                let item = Element(self.0.Item(i).map_err(erreur)?);
                if item.0.is_null() {
                    return Err("Icône disparue".into());
                }
                let point = self.0.GetItemPosition(item.0).map_err(erreur)?;
                let nom =
                    SHGetNameFromIDList(item.0, SIGDN_DESKTOPABSOLUTEPARSING).map_err(erreur)?;
                let id = String::from_utf16(nom.as_wide());
                CoTaskMemFree(Some(nom.0.cast()));
                let id = id.map_err(|_| "Identité illisible")?;
                if id.is_empty() || elements.insert(id.clone(), item).is_some() {
                    return Err("Identité d’icône ambiguë".into());
                }
                positions.insert(id, [point.x, point.y]);
            }
            if self.0.ItemCount(SVGIO_ALLVIEW).map_err(erreur)? != nombre {
                return Err("Bureau en cours de modification".into());
            }
        }
        if crate::ecran_virtuel::ecrans_du_bureau()? != ecrans {
            return Err("Configuration des écrans instable".into());
        }
        Ok(Releve {
            bureau: Bureau {
                ecrans,
                grille,
                positions,
                taille_temporaire: None,
            },
            elements,
        })
    }

    // Dans la même vue, les PIDL du relevé restent valides. Une vérification
    // de placement ne nécessite ni nouvelle résolution des noms ni allocation.
    pub(super) fn confirmer(
        &self,
        releve: &Releve,
        plan: &[(&str, Position)],
    ) -> Result<bool, String> {
        // SAFETY: les PIDL enfants restent détenus par le relevé pour la durée de l’appel.
        unsafe {
            if self.0.ItemCount(SVGIO_ALLVIEW).map_err(erreur)? as usize != releve.elements.len() {
                return Ok(false);
            }
            for &(id, cible) in plan {
                let Some(item) = releve.elements.get(id) else {
                    return Ok(false);
                };
                let Ok(p) = self.0.GetItemPosition(item.0) else {
                    return Ok(false);
                };
                if [p.x, p.y] != cible {
                    return Ok(false);
                }
            }
        }
        Ok(self.grille().map_err(erreur)? == releve.bureau.grille
            && crate::ecran_virtuel::ecrans_du_bureau()? == releve.bureau.ecrans)
    }

    pub fn placer(&self, releve: &Releve, mouvements: &[(&str, Position)]) -> Result<(), String> {
        if mouvements.is_empty() {
            return Ok(());
        }
        let mut ids = Vec::with_capacity(mouvements.len());
        let mut points = Vec::with_capacity(mouvements.len());
        for &(id, [x, y]) in mouvements {
            ids.push(
                releve
                    .elements
                    .get(id)
                    .ok_or("Icône disparue")?
                    .0
                    .cast_const(),
            );
            points.push(POINT { x, y });
        }
        if self.grille().map_err(erreur)? != releve.bureau.grille
            || crate::ecran_virtuel::ecrans_du_bureau()? != releve.bureau.ecrans
        {
            return Err("Configuration du bureau modifiée".into());
        }
        // SAFETY: les PIDL restent détenus par le relevé. Les deux tableaux ont la même taille.
        unsafe {
            self.0.SelectAndPositionItems(
                ids.len() as u32,
                ids.as_ptr(),
                Some(points.as_ptr()),
                SVSI_POSITIONITEM.0 as u32,
            )
        }
        .map_err(erreur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Bureau interactif requis, lecture seule"]
    fn lire_le_bureau() {
        let debut = std::time::Instant::now();
        avec_bureau(|vue| {
            let a = vue.lire()?.bureau;
            let b = vue.lire()?.bureau;
            println!(
                "{} écran(s), {} icônes, grille {:?}, deux lectures {:?}",
                a.ecrans.len(),
                a.positions.len(),
                a.grille,
                debut.elapsed()
            );
            assert!(a == b);
            Ok(())
        })
        .expect("lecture du bureau");
    }
}
