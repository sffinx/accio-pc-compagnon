//! Création et retrait limités à une configuration SCM précise.
use crate::installation::Composant;
use crate::service::{absent, erreur_systeme};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::PCWSTR;
use windows_service::service::{ServiceAccess, ServiceConfig, ServiceInfo, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

pub struct Service {
    pub configuration: ServiceInfo,
}

fn arguments(commande: &std::ffi::OsStr) -> Result<Vec<OsString>, String> {
    let large: Vec<u16> = commande.encode_wide().chain(Some(0)).collect();
    let mut nombre = 0;
    // SÛRETÉ : chaîne terminée, allocation de Windows libérée après copie des arguments.
    let tableau = unsafe { CommandLineToArgvW(PCWSTR(large.as_ptr()), &mut nombre) };
    if tableau.is_null() {
        return Err("Ligne de commande du service illisible.".into());
    }
    let resultat = if !(1..=64).contains(&nombre) {
        Err("Nombre d'arguments du service invalide.".into())
    } else {
        // SÛRETÉ : nombre et chaînes rendus par CommandLineToArgvW, encore alloués.
        Ok(
            unsafe { std::slice::from_raw_parts(tableau, nombre as usize) }
                .iter()
                .map(|s| {
                    // SÛRETÉ : chaîne terminée par Windows, valide jusqu'à LocalFree.
                    OsString::from_wide(unsafe { s.as_wide() })
                })
                .collect(),
        )
    };
    // SÛRETÉ : bloc unique rendu par CommandLineToArgvW.
    unsafe { LocalFree(Some(HLOCAL(tableau.cast()))) };
    resultat
}

pub(super) fn configuration_attendue(
    config: &ServiceConfig,
    info: &ServiceInfo,
) -> Result<bool, String> {
    let commande = arguments(config.executable_path.as_os_str())?;
    Ok(commande
        .first()
        .is_some_and(|p| p == info.executable_path.as_os_str())
        && commande[1..] == info.launch_arguments
        && config.service_type == info.service_type
        && config.start_type == info.start_type
        && config.error_control == info.error_control
        && config.display_name == info.display_name
        && config.dependencies == info.dependencies
        && config.load_order_group.is_none()
        && config
            .account_name
            .as_ref()
            .is_some_and(|s| s.eq_ignore_ascii_case("LocalSystem")))
}

pub(super) fn arreter(service: &windows_service::service::Service) -> Result<(), String> {
    let etat = service
        .query_status()
        .map_err(|e| erreur_systeme("État du service", e))?
        .current_state;
    if etat == ServiceState::Stopped {
        return Ok(());
    }
    if etat != ServiceState::StopPending {
        service
            .stop()
            .map_err(|e| erreur_systeme("Arrêt pour la bascule", e))?;
    }
    crate::service::attendre_etat(
        service,
        ServiceState::Stopped,
        std::time::Duration::from_secs(30),
    )
}

pub(super) fn demarrer(service: &windows_service::service::Service) -> Result<(), String> {
    service
        .start::<&std::ffi::OsStr>(&[])
        .map_err(|e| erreur_systeme("Démarrage du service", e))?;
    crate::service::attendre_etat(
        service,
        ServiceState::Running,
        std::time::Duration::from_secs(30),
    )
}

impl Service {
    /// Le service peut être enregistré avec la bonne configuration mais arrêté.
    /// Vérifier et démarrer sur le même handle, sans droit de modifier ou d’arrêter.
    pub(super) fn retablir(
        &self,
        reservation: &super::maintenance::Reservation,
    ) -> Result<(), String> {
        if !reservation.couvre(&self.configuration.launch_arguments) {
            return Err("Le profil réservé ne correspond pas au service.".into());
        }
        let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| erreur_systeme("Gestionnaire de services", e))?;
        let acces =
            ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::START;
        let service = scm
            .open_service(&self.configuration.name, acces)
            .map_err(|e| erreur_systeme("Ouverture du service installé", e))?;
        let config = service
            .query_config()
            .map_err(|e| erreur_systeme("Configuration du service installé", e))?;
        if !configuration_attendue(&config, &self.configuration)? {
            return Err("Le service ne correspond pas au reçu d’installation.".into());
        }
        let etat = service
            .query_status()
            .map_err(|e| erreur_systeme("État du service", e))?;
        match etat.current_state {
            ServiceState::Stopped => demarrer(&service),
            ServiceState::StartPending => crate::service::attendre_etat(
                &service,
                ServiceState::Running,
                std::time::Duration::from_secs(30),
            ),
            ServiceState::Running => Ok(()),
            _ => Err("Le service est en cours de maintenance.".into()),
        }
    }

    /// L'appelant a vérifié les deux versions et possède le verrou d'installation.
    /// Une réservation de diffusion couvre l'arrêt, le démarrage et le retour éventuel.
    pub(crate) fn basculer(
        &self,
        candidate: &ServiceInfo,
        avant: &[crate::pare_feu::Regle],
        apres: &[crate::pare_feu::Regle],
        reservation: &super::maintenance::Reservation,
        reprise: bool,
    ) -> Result<(), String> {
        if self.configuration.name != candidate.name
            || [&self.configuration, candidate]
                .iter()
                .any(|info| !reservation.couvre(&info.launch_arguments))
        {
            return Err("Le service ou le moteur ne permet pas une bascule hors diffusion.".into());
        }

        let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| erreur_systeme("Gestionnaire de services", e))?;
        let acces = ServiceAccess::QUERY_CONFIG
            | ServiceAccess::CHANGE_CONFIG
            | ServiceAccess::QUERY_STATUS
            | ServiceAccess::START
            | ServiceAccess::STOP;
        let service = scm
            .open_service(&candidate.name, acces)
            .map_err(|e| erreur_systeme("Ouverture du service à basculer", e))?;
        let lire = || {
            service
                .query_config()
                .map_err(|e| erreur_systeme("Configuration du service à basculer", e))
        };
        let restaurer = || {
            let actuelle = lire()?;
            if !configuration_attendue(&actuelle, &self.configuration)?
                && !configuration_attendue(&actuelle, candidate)?
            {
                return Err("Configuration du service remplacée pendant la bascule.".into());
            }
            arreter(&service)?;
            crate::pare_feu::basculer_programmes(apres, avant)?;
            service
                .change_config(&self.configuration)
                .map_err(|e| erreur_systeme("Rétablissement de la version précédente", e))?;
            demarrer(&service)
        };
        if reprise {
            return restaurer();
        }
        if !configuration_attendue(&lire()?, &self.configuration)?
            || !crate::pare_feu::presentes_precises(avant)?
        {
            return Err(
                "Configuration du service ou du pare-feu différente de la version installée."
                    .into(),
            );
        }
        let tentative = (|| {
            arreter(&service)?;
            crate::pare_feu::basculer_programmes(avant, apres)?;
            crate::service::configurer_recuperation(&service)?;
            service
                .change_config(candidate)
                .map_err(|e| erreur_systeme("Configuration de la nouvelle version", e))?;
            demarrer(&service)
        })();
        if let Err(erreur) = tentative {
            restaurer()
                .map_err(|e| format!("{erreur} Retour à la version précédente impossible : {e}"))?;
            return Err(format!("{erreur} ; version précédente redémarrée."));
        }
        Ok(())
    }
}

impl Composant for Service {
    fn nom(&self) -> &'static str {
        "service"
    }
    fn present(&self) -> Result<bool, String> {
        let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| erreur_systeme("Gestionnaire de services", e))?;
        let service = match scm.open_service(&self.configuration.name, ServiceAccess::QUERY_CONFIG)
        {
            Ok(s) => s,
            Err(e) if absent(&e) => return Ok(false),
            Err(e) => return Err(erreur_systeme("Lecture du service", e)),
        };
        let config = service
            .query_config()
            .map_err(|e| erreur_systeme("Configuration du service", e))?;
        if !configuration_attendue(&config, &self.configuration)? {
            return Err("Un autre service occupe ce nom ou sa configuration a changé.".into());
        }
        Ok(true)
    }
    fn installer(&mut self) -> Result<(), String> {
        crate::service::creer(&self.configuration)
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        if self.present()? {
            // Libéré avant le retrait des données, seulement après l'arrêt du service.
            let _reservation = if let Some(args) = self
                .configuration
                .launch_arguments
                .windows(2)
                .find(|a| a[0] == "--natif")
            {
                let profil = std::path::Path::new(&args[1]);
                let moteur = profil.parent().ok_or("Profil de service incorrect.")?;
                let reservation = super::maintenance::reserver_natif(moteur)?
                    .ok_or("Diffusion en cours. Attendez la fin de la session.")?;
                if !reservation.couvre(&self.configuration.launch_arguments) {
                    return Err("Profil de diffusion différent du service.".into());
                }
                Some(reservation)
            } else {
                None
            };
            let nom = self
                .configuration
                .name
                .to_str()
                .ok_or("Nom du service invalide.")?;
            crate::service::retirer(nom)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments_scm_avec_espaces_et_caracteres_litteraux() {
        let recus = arguments(std::ffi::OsStr::new(
            r#""C:\Program Files\Accio PC\accio-pc.exe" service "l'essai d’été $ ; $(x)" """#,
        ))
        .expect("arguments");
        let attendus: Vec<OsString> = [
            r"C:\Program Files\Accio PC\accio-pc.exe",
            "service",
            "l'essai d’été $ ; $(x)",
            "",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        assert_eq!(recus, attendus);
    }
}
