//! Tâche locale de mise à jour. Windows ne reçoit qu'un chemin du socle et une commande fixe.
use crate::installation::Composant;
use crate::pare_feu::Com;
use std::path::{Path, PathBuf};
use windows::Win32::Security::{
    IsWellKnownSid, LookupAccountNameW, PSID, SECURITY_MAX_SID_SIZE, SID_NAME_USE,
    WinLocalSystemSid,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface, PCWSTR, PWSTR};

pub(super) struct Tache {
    nom: &'static str,
    arguments: &'static str,
    executable: PathBuf,
    pub active: bool,
}

fn compte_systeme(compte: &BSTR) -> windows::core::Result<bool> {
    if compte.as_ref() == "S-1-5-18".encode_utf16().collect::<Vec<_>>() {
        return Ok(true);
    }
    let mut mots = [0u32; SECURITY_MAX_SID_SIZE.div_ceil(4) as usize];
    let sid = PSID(mots.as_mut_ptr().cast());
    let mut taille = SECURITY_MAX_SID_SIZE;
    let mut domaine = [0u16; 256];
    let mut longueur = domaine.len() as u32;
    let mut usage = SID_NAME_USE::default();
    // SÛRETÉ : chaîne Windows terminée et tampons de sortie alignés de tailles indiquées.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(compte.as_ptr()),
            Some(sid),
            &mut taille,
            Some(PWSTR(domaine.as_mut_ptr())),
            &mut longueur,
            &mut usage,
        )?;
        Ok(IsWellKnownSid(sid, WinLocalSystemSid).as_bool())
    }
}

impl Tache {
    pub fn nouvelle(version: &Path, essai: bool, active: bool) -> Self {
        let (nom, arguments) = if essai {
            ("Accio PC - mise à jour essai", "socle synchroniser-essai")
        } else {
            ("Accio PC - mise à jour", "socle synchroniser")
        };
        Self {
            nom,
            arguments,
            executable: version.join("accio-pc.exe"),
            active,
        }
    }
    fn xml(&self) -> Result<String, String> {
        let chemin = self
            .executable
            .to_str()
            .ok_or("Chemin de tâche invalide.")?;
        let chemin = chemin
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        Ok(format!(
            r#"<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Source>Accio PC</Source><URI>\{}</URI></RegistrationInfo>
<Triggers><BootTrigger><Delay>PT1M</Delay></BootTrigger><CalendarTrigger><Repetition><Interval>PT15M</Interval><Duration>P1D</Duration></Repetition><StartBoundary>2026-01-01T00:00:00</StartBoundary><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger></Triggers>
<Principals><Principal id="Socle"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT30M</ExecutionTimeLimit></Settings>
<Actions Context="Socle"><Exec><Command>{chemin}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>"#,
            self.nom, self.arguments
        ))
    }

    fn dossier() -> Result<ITaskFolder, String> {
        // SÛRETÉ : COM initialisé, connexion locale, paramètres optionnels vides.
        let racine = (|| unsafe {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let vide = VARIANT::default();
            service.Connect(&vide, &vide, &vide, &vide)?;
            service.GetFolder(&BSTR::from("\\"))
        })()
        .map_err(|e: windows::core::Error| format!("Planificateur Windows : {e}"))?;
        Ok(racine)
    }

    fn lire(&self, racine: &ITaskFolder) -> Result<Option<IRegisteredTask>, String> {
        // SÛRETÉ : interface valide, nom fixe du produit.
        match unsafe { racine.GetTask(&BSTR::from(self.nom)) } {
            Ok(tache) => Ok(Some(tache)),
            Err(e) if e.code().0 as u32 == 0x80070002 => Ok(None),
            Err(e) => Err(format!("Lecture de la tâche de mise à jour : {e}")),
        }
    }

    fn reconnaitre(&self, tache: &IRegisteredTask) -> Result<bool, String> {
        // SÛRETÉ : toutes les interfaces et les chaînes de sortie restent vivantes pendant les appels.
        (|| unsafe {
            let def = tache.Definition()?;
            let actions = def.Actions()?;
            let mut n = 0;
            actions.Count(&mut n)?;
            if n != 1 {
                return Ok(false);
            }
            let exec: IExecAction = actions.get_Item(1)?.cast()?;
            let mut chemin = BSTR::new();
            let mut args = BSTR::new();
            let mut dossier = BSTR::new();
            exec.Path(&mut chemin)?;
            exec.Arguments(&mut args)?;
            exec.WorkingDirectory(&mut dossier)?;
            let mut source = BSTR::new();
            def.RegistrationInfo()?.Source(&mut source)?;
            let mut compte = BSTR::new();
            let principal = def.Principal()?;
            principal.UserId(&mut compte)?;
            let mut mode = TASK_LOGON_TYPE::default();
            principal.LogonType(&mut mode)?;
            Ok(
                String::from_utf16_lossy(&chemin) == self.executable.to_string_lossy()
                    && String::from_utf16_lossy(&args) == self.arguments
                    && dossier.is_empty()
                    && String::from_utf16_lossy(&source) == "Accio PC"
                    && mode == TASK_LOGON_SERVICE_ACCOUNT
                    && compte_systeme(&compte)?,
            )
        })()
        .map_err(|e: windows::core::Error| format!("Contrôle de la tâche de mise à jour : {e}"))
    }

    fn enregistrer(&self, racine: &ITaskFolder, mode: TASK_CREATION) -> Result<(), String> {
        let xml = BSTR::from(self.xml()?);
        let vide = VARIANT::default();
        // SÛRETÉ : compte système identifié par son SID, aucun mot de passe, DACL réservée au système et aux administrateurs.
        unsafe {
            racine.RegisterTask(
                &BSTR::from(self.nom),
                &xml,
                mode.0,
                &VARIANT::from("S-1-5-18"),
                &vide,
                TASK_LOGON_SERVICE_ACCOUNT,
                &VARIANT::from("D:P(A;;GA;;;SY)(A;;GA;;;BA)"),
            )
        }
        .map_err(|e| format!("Enregistrement de la tâche de mise à jour : {e}"))?;
        Ok(())
    }

    pub fn orienter(&self, autre: &Self) -> Result<(), String> {
        if self.active != autre.active {
            return Err("Changement de planification incompatible.".into());
        }
        if !self.active {
            return Ok(());
        }
        let _com = Com::initialiser()?;
        let racine = Self::dossier()?;
        let tache = self.lire(&racine)?.ok_or("Tâche de mise à jour absente.")?;
        if autre.reconnaitre(&tache)? {
            return Ok(());
        }
        if !self.reconnaitre(&tache)? {
            return Err("Tâche de mise à jour modifiée : bascule refusée.".into());
        }
        autre.enregistrer(&racine, TASK_UPDATE)
    }
}

impl Composant for Tache {
    fn nom(&self) -> &'static str {
        "mise-à-jour"
    }
    fn present(&self) -> Result<bool, String> {
        if !self.active {
            return Ok(true);
        }
        let _com = Com::initialiser()?;
        let racine = Self::dossier()?;
        match self.lire(&racine)? {
            None => Ok(false),
            Some(t) if self.reconnaitre(&t)? => Ok(true),
            Some(_) => Err("Une autre tâche occupe le nom de la mise à jour.".into()),
        }
    }
    fn installer(&mut self) -> Result<(), String> {
        let _com = Com::initialiser()?;
        let racine = Self::dossier()?;
        self.enregistrer(&racine, TASK_CREATE)
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        let _com = Com::initialiser()?;
        let racine = Self::dossier()?;
        if let Some(tache) = self.lire(&racine)? {
            if !self.reconnaitre(&tache)? {
                return Err("Tâche de mise à jour étrangère : retrait refusé.".into());
            }
            // SÛRETÉ : nom fixe et attribution contrôlée.
            unsafe { racine.DeleteTask(&BSTR::from(self.nom), 0) }
                .map_err(|e| format!("Retrait de la tâche de mise à jour : {e}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Planificateur Windows réel, définition en mémoire sans inscription"]
    fn definition_de_recherche_planifiee() -> Result<(), String> {
        let _com = Com::initialiser()?;
        for essai in [false, true] {
            let tache = Tache::nouvelle(
                Path::new(r"C:\Program Files\Accio PC & test\Versions\12"),
                essai,
                true,
            );
            let xml = BSTR::from(tache.xml()?);
            // SÛRETÉ : interfaces locales en mémoire. Aucun enregistrement ni lancement.
            (|| -> windows::core::Result<()> {
                unsafe {
                    let service: ITaskService =
                        CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                    let vide = VARIANT::default();
                    service.Connect(&vide, &vide, &vide, &vide)?;
                    let definition = service.NewTask(0)?;
                    definition.SetXmlText(&xml)?;
                    let mut nombre = 0;
                    definition.Triggers()?.Count(&mut nombre)?;
                    assert_eq!(nombre, 2);
                    let actions = definition.Actions()?;
                    actions.Count(&mut nombre)?;
                    assert_eq!(nombre, 1);
                    let action: IExecAction = actions.get_Item(1)?.cast()?;
                    let mut chemin = BSTR::new();
                    let mut arguments = BSTR::new();
                    action.Path(&mut chemin)?;
                    action.Arguments(&mut arguments)?;
                    assert_eq!(
                        String::from_utf16_lossy(&chemin),
                        tache.executable.to_string_lossy()
                    );
                    assert_eq!(String::from_utf16_lossy(&arguments), tache.arguments);
                    Ok(())
                }
            })()
            .map_err(|e| format!("Validation du planificateur : {e}"))?;
        }
        Ok(())
    }
}
