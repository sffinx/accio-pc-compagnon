//! Création et retrait limités à une configuration SCM précise.
use crate::installation::Composant;
use crate::service::{absent, erreur_systeme};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::PCWSTR;
use windows_service::service::{ServiceAccess, ServiceInfo};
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
        let mut attendu = vec![
            self.configuration
                .executable_path
                .as_os_str()
                .to_os_string(),
        ];
        attendu.extend(self.configuration.launch_arguments.iter().cloned());
        if arguments(config.executable_path.as_os_str())? != attendu
            || config.service_type != self.configuration.service_type
            || config.start_type != self.configuration.start_type
            || config
                .account_name
                .as_ref()
                .is_none_or(|s| !s.eq_ignore_ascii_case("LocalSystem"))
        {
            return Err("Un autre service occupe ce nom ou sa configuration a changé.".into());
        }
        Ok(true)
    }
    fn installer(&mut self) -> Result<(), String> {
        crate::service::creer(&self.configuration)
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        if self.present()? {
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
