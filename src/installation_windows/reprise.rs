//! Passage depuis le service d’essai 0.2.5 posé sans inventaire.
//! Ne jamais lui attribuer un reçu du socle. Son profil reste le point de retour.
use super::{appli, dossiers::Emplacements, fichiers, maintenance, service, socle::existe};
use crate::installation::Composant;
use crate::service::{absent, erreur_systeme};
use std::fs;
use std::path::{Path, PathBuf};
use windows_service::service::{
    Service, ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState,
    ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

pub(super) const BASE: u16 = 52989;
const NOM: &str = "AccioPCMigrationIPhone";
pub(super) const ETAPE: &str = "reprise du compte d’essai";

// Empreintes du manifeste hybride 0.2.5. Aucun exécutable de l’essai n’est copié.
const BINAIRES: [(&str, &str); 4] = [
    (
        "accio-pc.exe",
        "499609791c08e5e19064879d1b4743d74f5faf985903d3545fc5eb7621ae37c4",
    ),
    (
        "accio-pc-reseau.exe",
        "a9600c5613715c08a4dd9a03bcad900a2c03632193d5bd13df60d5360af83181",
    ),
    (
        "punktfunk-host.exe",
        "c81213c546f39a6556e9a8d9de4b68b2a7083c94105c12bbbfb533287a709765",
    ),
    (
        "punktfunk-capture-worker.exe",
        "b3b75bec22a528840439bd7f786153def235b9383666bb43cff652a0948a3710",
    ),
];

fn configuration(bin: &Path, profil: &Path, mode: ServiceStartType) -> ServiceInfo {
    let fichier = |p: &Path| p.to_string_lossy().replace('\\', "/");
    ServiceInfo {
        name: NOM.into(),
        display_name: "Accio PC - essai iPhone".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: mode,
        error_control: ServiceErrorControl::Normal,
        executable_path: bin.join("accio-pc.exe"),
        launch_arguments: vec![
            "service".into(),
            "--nom".into(),
            NOM.into(),
            "--moteur".into(),
            fichier(bin).into(),
            "--journal".into(),
            fichier(&profil.join("service.log")).into(),
            "--identifiants".into(),
            fichier(&profil.join("historique/identifiants.json")).into(),
            "--natif".into(),
            fichier(&profil.join("Punktfunk")).into(),
            "--reseau".into(),
            fichier(&profil.join("reseau")).into(),
            "--base".into(),
            BASE.to_string().into(),
        ],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    }
}

fn verifier_executables(bin: &Path) -> Result<(), String> {
    fichiers::ordinaire(bin, true)?;
    for (f, sha) in BINAIRES {
        if appli::empreinte(&bin.join(f))? != sha {
            return Err(
                "La version du service d’essai ne correspond pas au paquet vérifié.".into(),
            );
        }
    }
    Ok(())
}

pub(super) struct Source {
    service: Service,
    original: ServiceInfo,
    profil: PathBuf,
    reservation: maintenance::Reservation,
    bascule: bool,
    copie_commencee: bool,
}

impl Source {
    pub(super) fn detecter(lieux: &Emplacements, reprendre: bool) -> Result<Option<Self>, String> {
        if lieux.essai {
            return Ok(None);
        }
        let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| erreur_systeme("Gestionnaire de services", e))?;
        let droits = ServiceAccess::QUERY_CONFIG
            | ServiceAccess::QUERY_STATUS
            | ServiceAccess::CHANGE_CONFIG
            | ServiceAccess::START
            | ServiceAccess::STOP;
        let ancien = match scm.open_service(NOM, droits) {
            Ok(s) => s,
            Err(e) if absent(&e) => return Ok(None),
            Err(e) => return Err(erreur_systeme("Service d’essai", e)),
        };
        let config = ancien
            .query_config()
            .map_err(|e| erreur_systeme("Configuration de l’essai", e))?;
        let mode = config.start_type;
        let etat = ancien
            .query_status()
            .map_err(|e| erreur_systeme("État de l’essai", e))?
            .current_state;
        // Une ancienne copie archivée ne doit jamais recréer un profil supprimé.
        if mode == ServiceStartType::OnDemand && etat == ServiceState::Stopped {
            return Ok(None);
        }
        let bin = lieux
            .programmes
            .with_file_name("Accio PC - Essai Punktfunk");
        let profil = lieux.donnees.join("MigrationIPhone");
        let original = configuration(&bin, &profil, mode);
        if !matches!(
            mode,
            ServiceStartType::AutoStart | ServiceStartType::OnDemand
        ) || etat != ServiceState::Running
            || !service::configuration_attendue(&config, &original)?
        {
            return Err("Service d’essai non reconnu ou en transition.".into());
        }
        if !reprendre && existe(&lieux.donnees.join("Socle"))? {
            return Err("Deux profils existent. Reprise interrompue sans les fusionner.".into());
        }
        verifier_executables(&bin)?;
        for p in [
            &lieux.donnees,
            &profil,
            &profil.join("Punktfunk"),
            &profil.join("reseau"),
        ] {
            fichiers::ordinaire(p, true)?;
            crate::dossiers::proteger(p, crate::dossiers::SYSTEME)?;
        }
        for f in [
            "Punktfunk/accio-native.dpapi",
            "Punktfunk/uniqueid",
            "Punktfunk/accio-session.lock",
        ] {
            fichiers::ordinaire(&profil.join(f), false)?;
        }
        let reservation =
            maintenance::reserver_natif(&profil)?.ok_or("Diffusion en cours. Reprise différée.")?;
        Ok(Some(Self {
            service: ancien,
            original,
            profil,
            reservation,
            bascule: false,
            copie_commencee: false,
        }))
    }

    fn transferer(&mut self, cible: &Path) -> Result<(), String> {
        let avant = self
            .service
            .query_config()
            .map_err(|e| erreur_systeme("Contrôle du service d’essai", e))?;
        if !service::configuration_attendue(&avant, &self.original)?
            || !self.reservation.couvre(&self.original.launch_arguments)
        {
            return Err("Configuration de l’essai modifiée.".into());
        }
        let bin = self
            .original
            .executable_path
            .parent()
            .ok_or("Répertoire absent.")?;
        verifier_executables(bin)?;
        // Une reprise ne doit jamais écraser le profil conservé d’une installation.
        for nom in ["Moteur", "Reseau"] {
            let dossier = cible.join(nom);
            fichiers::ordinaire(&dossier, true)?;
            if fs::read_dir(&dossier)
                .map_err(|e| format!("Inventaire du profil : {e}"))?
                .next()
                .is_some()
            {
                return Err("Dossier de reprise non vide. Les données sont conservées.".into());
            }
        }
        self.bascule = true;
        service::arreter(&self.service)?;
        if self.original.start_type == ServiceStartType::AutoStart {
            self.service
                .change_config(&configuration(
                    bin,
                    &self.profil,
                    ServiceStartType::OnDemand,
                ))
                .map_err(|e| erreur_systeme("Archivage du service d’essai", e))?;
        }
        if !crate::ports::pris(BASE).is_empty() {
            return Err("Les ports de l’essai sont encore occupés.".into());
        }
        self.copie_commencee = true;
        let moteur = cible.join("Moteur");
        for nom in ["compagnon.json", "proprietaires.json"] {
            let fichier = self.profil.join(nom);
            if existe(&fichier)? {
                copier_fichier(&fichier, &moteur.join(nom))?;
            }
        }
        let natif = moteur.join("Punktfunk");
        fs::create_dir(&natif).map_err(|e| format!("Création du profil natif : {e}"))?;
        copier_dossier(&self.profil.join("Punktfunk"), &natif, 0, true)?;
        copier_dossier(&self.profil.join("reseau"), &cible.join("Reseau"), 0, false)?;
        Ok(())
    }

    fn restaurer(&mut self) -> Result<(), String> {
        if !self.bascule {
            return Ok(());
        }
        let bin = self
            .original
            .executable_path
            .parent()
            .ok_or("Répertoire absent.")?;
        verifier_executables(bin)?;
        let config = self
            .service
            .query_config()
            .map_err(|e| erreur_systeme("Relecture du service d’essai", e))?;
        if !service::configuration_attendue(&config, &self.original)? {
            if !service::configuration_attendue(
                &config,
                &configuration(bin, &self.profil, ServiceStartType::OnDemand),
            )? {
                return Err("Configuration du service d’essai remplacée.".into());
            }
            self.service
                .change_config(&self.original)
                .map_err(|e| erreur_systeme("Rétablissement du service d’essai", e))?;
        }
        if self
            .service
            .query_status()
            .map_err(|e| erreur_systeme("État de l’essai", e))?
            .current_state
            != ServiceState::Running
        {
            service::demarrer(&self.service)?;
        }
        self.bascule = false;
        Ok(())
    }
}

fn copier_fichier(source: &Path, cible: &Path) -> Result<(), String> {
    fichiers::ordinaire(source, false)?;
    let mut entree = fs::File::open(source).map_err(|e| format!("Lecture du profil : {e}"))?;
    let mut sortie =
        fs::File::create_new(cible).map_err(|e| format!("Création du profil : {e}"))?;
    std::io::copy(&mut entree, &mut sortie)
        .and_then(|_| sortie.sync_all())
        .map_err(|e| format!("Copie du profil : {e}"))?;
    if appli::empreinte(source)? != appli::empreinte(cible)? {
        return Err("Copie du profil différente.".into());
    }
    Ok(())
}

fn copier_dossier(source: &Path, cible: &Path, niveau: usize, natif: bool) -> Result<(), String> {
    if niveau > 16 {
        return Err("Arborescence du profil inattendue.".into());
    }
    fichiers::ordinaire(source, true)?;
    fichiers::ordinaire(cible, true)?;
    for entree in fs::read_dir(source).map_err(|e| format!("Profil inaccessible : {e}"))? {
        let entree = entree.map_err(|e| format!("Lecture du profil : {e}"))?;
        let nom = entree.file_name();
        // Ces données transitoires sont liées au processus ou à la session précédente.
        if natif
            && niveau == 0
            && [
                "captures",
                "client-logs",
                "accio-session.lock",
                "capture-session.json",
                "mgmt-endpoint",
                "mgmt-token",
            ]
            .iter()
            .any(|f| nom.eq_ignore_ascii_case(f))
        {
            continue;
        }
        let dest = cible.join(nom);
        let chemin = entree.path();
        if entree
            .file_type()
            .map_err(|e| format!("Type du fichier : {e}"))?
            .is_dir()
        {
            fichiers::ordinaire(&chemin, true)?;
            fs::create_dir(&dest).map_err(|e| format!("Dossier du profil : {e}"))?;
            copier_dossier(&chemin, &dest, niveau + 1, natif)?;
        } else {
            copier_fichier(&chemin, &dest)?;
        }
    }
    Ok(())
}

pub(super) struct Reprise<'a> {
    pub source: Option<&'a mut Source>,
    pub cible: &'a Path,
}

impl Composant for Reprise<'_> {
    fn nom(&self) -> &'static str {
        ETAPE
    }
    fn present(&self) -> Result<bool, String> {
        Ok(self.source.is_none())
    }
    fn installer(&mut self) -> Result<(), String> {
        self.source
            .as_mut()
            .ok_or("Service d’essai absent.")?
            .transferer(self.cible)
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        // Un retrait ultérieur du produit n’a pas à réactiver un ancien réseau.
        if let Some(s) = self.source.as_mut() {
            s.restaurer()?;
            if s.copie_commencee {
                // Seulement les copies de la transaction en échec. La source est intacte.
                // L’annulation d’un pilote peut ensuite nécessiter un redémarrage.
                for nom in ["Moteur", "Reseau"] {
                    let dossier = self.cible.join(nom);
                    fichiers::retirer_arbre(self.cible, &dossier)?;
                    crate::dossiers::proteger(&dossier, crate::dossiers::SYSTEME)?;
                }
                s.copie_commencee = false;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profil_sans_fichiers_de_session_ni_ecrasement() -> Result<(), String> {
        let dossier =
            std::env::temp_dir().join(format!("accio-reprise-native-{}", std::process::id()));
        let source = dossier.join("source");
        let cible = dossier.join("cible");
        fs::create_dir(&dossier).expect("dossier neuf");
        fs::create_dir(&source).expect("source");
        fs::create_dir(&cible).expect("cible");
        for f in [
            "uniqueid",
            "paired.json",
            "mgmt-token",
            "accio-session.lock",
            "capture-session.json",
        ] {
            fs::write(source.join(f), b"temoin").expect("témoin");
        }
        copier_dossier(&source, &cible, 0, true)?;
        assert_eq!(fs::read_dir(&cible).expect("lecture").count(), 2);
        for f in ["uniqueid", "paired.json"] {
            assert_eq!(fs::read(cible.join(f)).expect("copie"), b"temoin");
        }
        assert!(copier_dossier(&source, &cible, 0, true).is_err());
        fs::remove_dir_all(&dossier).expect("nettoyage");
        Ok(())
    }
}
