//! Une fenêtre par session Windows. Le second lancement ne transmet aucun argument libre.
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject,
};
use windows::core::HSTRING;

struct Objet(HANDLE);
impl Drop for Objet {
    fn drop(&mut self) {
        // SÛRETÉ : chaque objet détient une poignée valide créée ici, fermée une seule fois.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct Instance {
    _verrou: Objet,
    ouvrir: Objet,
    associer: Objet,
    fermer: Objet,
}

impl Instance {
    pub fn prendre(association: bool, arriere_plan: bool) -> Result<Option<Self>, String> {
        Self::dans_session(r"Local\Sffinx.AccioPC.Bureau", association, arriere_plan)
    }

    fn dans_session(
        nom: &str,
        association: bool,
        arriere_plan: bool,
    ) -> Result<Option<Self>, String> {
        let signal = |suffixe: &str| {
            let nom = HSTRING::from(format!("{nom}.{suffixe}"));
            // SÛRETÉ : noms UTF-16 valides et événements à remise à zéro automatique.
            unsafe { CreateEventW(None, false, false, &nom) }
                .map(Objet)
                .map_err(|e| e.to_string())
        };
        // Les deux événements doivent exister avant de rendre le verrou visible.
        let ouvrir = signal("Ouvrir")?;
        let associer = signal("Associer")?;
        let nom = HSTRING::from(nom);
        // SÛRETÉ : nom vivant durant l’appel. Lire le résultat avant tout autre appel Win32.
        let (verrou, existe) = unsafe {
            let h = CreateMutexW(None, false, &nom).map_err(|e| e.to_string())?;
            (Objet(h), GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if !existe {
            return Ok(Some(Self {
                _verrou: verrou,
                fermer: signal(&format!("Fermer.{}", std::process::id()))?,
                ouvrir,
                associer,
            }));
        }
        if !arriere_plan {
            let cible = if association { &associer } else { &ouvrir };
            // SÛRETÉ : poignée d’événement détenue jusqu’au retour.
            unsafe { SetEvent(cible.0) }.map_err(|e| e.to_string())?;
        }
        Ok(None)
    }

    pub fn fermeture_demandee(&self) -> bool {
        // SÛRETÉ : événement du seul processus détenant la fenêtre de ce compte.
        unsafe { WaitForSingleObject(self.fermer.0, 0) == WAIT_OBJECT_0 }
    }

    pub fn demandes(&self) -> (bool, bool) {
        // SÛRETÉ : lecture sans attente, les deux poignées appartiennent à cette instance.
        unsafe {
            (
                WaitForSingleObject(self.ouvrir.0, 0) == WAIT_OBJECT_0,
                WaitForSingleObject(self.associer.0, 0) == WAIT_OBJECT_0,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lancement_unique_rappel_sans_double_fenetre() -> Result<(), String> {
        let nom = format!(r"Local\AccioEssaiBureau.{}", std::process::id());
        let lancer = |association, discret| Instance::dans_session(&nom, association, discret);
        let premier = lancer(false, false)?.ok_or("Session déjà prise.")?;
        assert!(lancer(false, true)?.is_none());
        assert_eq!(premier.demandes(), (false, false));
        assert!(lancer(false, false)?.is_none());
        assert_eq!(premier.demandes(), (true, false));
        assert!(lancer(true, false)?.is_none());
        assert_eq!(premier.demandes(), (false, true));
        assert_eq!(premier.demandes(), (false, false));
        assert!(!premier.fermeture_demandee());
        // SÛRETÉ : poignée d’essai, distincte de celle du bureau réel.
        unsafe { SetEvent(premier.fermer.0) }.map_err(|e| e.to_string())?;
        assert!(premier.fermeture_demandee());
        assert!(!premier.fermeture_demandee());
        drop(premier);
        assert!(lancer(false, false)?.is_some());
        Ok(())
    }
}
