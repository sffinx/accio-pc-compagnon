//! Installation et retrait du socle à partir d'une version vérifiée.
use super::{
    dossiers, fichiers, pare_feu::PareFeu, pilote_ecran::PiloteEcran,
    pilote_manette::PiloteManette, reprise, service::Service,
};
use crate::installation::{Composant, Progression, Recu};
use crate::mises_a_jour::{PaquetVerifie, Version, lire_borne};
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

pub mod actualisation;
mod renouvellement;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    sequence: u64,
    creee: bool,
    bascule_commencee: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Etat {
    sequence: u64,
    base: u16,
    programmes_crees: bool,
    versions_creees: bool,
    donnees_creees: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reglages_ecran_crees: bool,
    version_creee: bool,
    espace_cree: bool,
    retrait_version: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    certificat_alpha: Option<String>,
    #[serde(default)]
    cache_cree: bool,
    #[serde(default)]
    transition: Option<Transition>,
    #[serde(default)]
    refusee: u64,
    #[serde(default)]
    nettoyage: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retrait_pilote: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reprise_essai: bool,
    composants: Vec<Recu>,
}

impl Etat {
    fn nouveau(
        sequence: u64,
        base: u16,
        programmes_crees: bool,
        versions_creees: bool,
        donnees_creees: bool,
    ) -> Self {
        Self {
            sequence,
            base,
            programmes_crees,
            versions_creees,
            donnees_creees,
            reglages_ecran_crees: false,
            version_creee: false,
            espace_cree: false,
            retrait_version: false,
            certificat_alpha: None,
            cache_cree: false,
            transition: None,
            refusee: 0,
            nettoyage: None,
            retrait_pilote: false,
            reprise_essai: false,
            composants: Vec::new(),
        }
    }

    fn verifier_installation_complete(&self) -> Result<(), String> {
        if self.retrait_version
            || self.transition.is_some()
            || self.composants.iter().any(|r| !r.termine)
            || ["service", "pare-feu"]
                .iter()
                .any(|nom| !self.composants.iter().any(|r| r.composant == *nom))
        {
            return Err("Installation incomplète ou opération en cours.".into());
        }
        Ok(())
    }

    fn reprise_possible(&self, sequence: u64) -> Result<(), String> {
        if self.sequence != sequence
            || !self.espace_cree
            || self.base != reprise::BASE
            || self.transition.is_some()
            || self.retrait_version
            || self
                .composants
                .iter()
                .any(|r| !r.termine || matches!(r.composant.as_str(), "service" | reprise::ETAPE))
        {
            return Err("Reprise du profil impossible : état de la copie incertain.".into());
        }
        Ok(())
    }

    fn garder(&self, fichier: &Path) -> Result<(), String> {
        let octets = serde_json::to_vec(self).map_err(|e| format!("Inventaire du socle : {e}"))?;
        crate::config_moteur::ecrire_atomique(fichier, &octets)
    }

    fn lire(fichier: &Path) -> Result<Self, String> {
        fichiers::ordinaire(fichier, false)?;
        let etat: Self = serde_json::from_slice(&lire_borne(fichier, 16384)?)
            .map_err(|e| format!("Inventaire du socle illisible : {e}"))?;
        if etat.sequence == 0 || !base_autorisee(etat.base) {
            return Err("Séquence ou base réseau invalide dans l'inventaire du socle.".into());
        }
        Ok(etat)
    }
}

pub(crate) fn version_installee(versions: &Path, windows: u32) -> Result<(u64, Version), String> {
    let etat = Etat::lire(&versions.join("installation.json"))?;
    etat.verifier_installation_complete()?;
    let dossier = versions.join(etat.sequence.to_string());
    let paquet = PaquetVerifie::ouvrir_installe(&dossier, windows)?;
    paquet.verifier_version(&dossier)?;
    if paquet.manifeste().sequence != etat.sequence {
        return Err("Séquence du manifeste installé différente de l'inventaire.".into());
    }
    Ok((etat.sequence, paquet.manifeste().version))
}

// Le verrou du socle protège le reçu et la création du cache entre deux processus.
pub(crate) fn cache_telechargement(versions: &Path) -> Result<PathBuf, String> {
    let fichier = versions.join("installation.json");
    let mut etat = Etat::lire(&fichier)?;
    let cache = versions.join("Telechargements");
    if !etat.cache_cree {
        if existe(&cache)? {
            return Err("Dossier de téléchargement étranger : utilisation refusée.".into());
        }
        etat.cache_cree = true;
        etat.garder(&fichier)?;
    }
    if !existe(&cache)? {
        std::fs::create_dir(&cache)
            .map_err(|e| format!("Création du cache de téléchargement : {e}"))?;
    }
    fichiers::ordinaire(&cache, true)?;
    Ok(cache)
}

pub(super) fn existe(chemin: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(chemin) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("État de {} : {e}", chemin.display())),
    }
}

// Le verrou est dans Program Files, en dehors des dossiers qu'un retrait peut supprimer.
pub(crate) fn chemin_verrou(programmes: &Path) -> PathBuf {
    programmes.with_extension("installation.lock")
}

pub(crate) fn verrou(lieux: &dossiers::Emplacements) -> Result<std::fs::File, String> {
    prendre_verrou(&chemin_verrou(&lieux.programmes), Duration::ZERO)
}

// Une recherche planifiée peut encore vérifier le canal pendant le clic sur Installer.
// Seul l'assistant attend. Les tâches automatiques et le service restent non bloquants.
fn verrou_assistant(lieux: &dossiers::Emplacements) -> Result<std::fs::File, String> {
    prendre_verrou(&chemin_verrou(&lieux.programmes), Duration::from_secs(90))
}

fn prendre_verrou(chemin: &Path, attente: Duration) -> Result<std::fs::File, String> {
    let debut = Instant::now();
    loop {
        let erreur = match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(chemin)
        {
            Ok(fichier) => return Ok(fichier),
            Err(e) => e,
        };
        // Windows peut aussi renvoyer ERROR_ACCESS_DENIED pour un fichier
        // ouvert en suppression à la fermeture. Ne jamais le supprimer nous-mêmes.
        let occupe = erreur.kind() == ErrorKind::AlreadyExists
            || erreur.raw_os_error() == Some(32)
            || (erreur.kind() == ErrorKind::PermissionDenied && chemin.is_file());
        if !occupe {
            return Err(format!("Verrou de l’installation du socle : {erreur}"));
        }
        let restant = attente.saturating_sub(debut.elapsed());
        if restant.is_zero() {
            return Err("Maintenance déjà en cours. Réessayez dans quelques instants.".into());
        }
        std::thread::sleep(restant.min(Duration::from_millis(200)));
    }
}

const MARQUE: &[u8] = b"Accio PC - donnees du socle v1\n";

const BASE_CONSERVEE: &str = "base-reseau.json";

fn base_autorisee(base: u16) -> bool {
    base == reprise::BASE || crate::ports::candidates().any(|b| b == base)
}

// Le QR d’un appareil déjà associé reste lié à la même plage après réinstallation.
fn base_conservee(moteur: &Path) -> Result<Option<u16>, String> {
    let fichier = moteur.join(BASE_CONSERVEE);
    if !existe(&fichier)? {
        return Ok(None);
    }
    fichiers::ordinaire(&fichier, false)?;
    let base: u16 = serde_json::from_slice(&lire_borne(&fichier, 8)?)
        .map_err(|_| "Port conservé illisible.")?;
    if !base_autorisee(base) {
        return Err("Port conservé non reconnu.".into());
    }
    Ok(Some(base))
}

fn conserver_base(moteur: &Path, base: u16) -> Result<(), String> {
    fichiers::ordinaire(moteur, true)?;
    match base_conservee(moteur)? {
        Some(ancien) if ancien == base => Ok(()),
        Some(_) => Err("Le port conservé diffère du service.".into()),
        None => {
            let fichier = moteur.join(BASE_CONSERVEE);
            crate::config_moteur::ecrire_atomique(&fichier, base.to_string().as_bytes())
        }
    }
}

fn espace_donnees(
    lieux: &dossiers::Emplacements,
    etat: &Etat,
    installer: bool,
) -> Result<PathBuf, String> {
    let espace = lieux.donnees.join("Socle");
    if !installer && !existe(&lieux.donnees)? {
        return Ok(espace);
    }
    crate::dossiers::proteger(&lieux.donnees, crate::dossiers::SYSTEME)?;
    if !installer && !existe(&espace)? {
        return Ok(espace);
    }
    let neuf = !existe(&espace)?;
    if neuf && !etat.espace_cree {
        return Err("Dossier de données conservé introuvable.".into());
    }
    let marque = espace.join("propriete");
    if neuf {
        crate::dossiers::proteger(&espace, crate::dossiers::SYSTEME)?;
        std::fs::File::create_new(&marque)
            .and_then(|mut f| {
                f.write_all(MARQUE)?;
                f.sync_all()
            })
            .map_err(|e| format!("Création du reçu des données : {e}"))?;
    } else {
        fichiers::ordinaire(&espace, true)?;
        fichiers::ordinaire(&marque, false)?;
        if lire_borne(&marque, 128)? != MARQUE {
            return Err("Dossier de données étranger : utilisation refusée.".into());
        }
        crate::dossiers::proteger(&espace, crate::dossiers::SYSTEME)?;
    }
    Ok(espace)
}

fn execution(
    lieux: &dossiers::Emplacements,
    version: &Path,
    espace: &Path,
    base: u16,
    paquet: &PaquetVerifie,
) -> Result<(Service, PareFeu), String> {
    let exe = version.join("accio-pc.exe");
    let moteur = version.join("engine");
    let natif = paquet.manifeste().moteur_natif;
    let canal = crate::service::CanalService {
        natif: natif.then(|| espace.join("Moteur/Punktfunk")),
        identifiants: espace.join("Moteur/identifiants.dpapi"),
        essai: lieux.essai,
    };
    let reseau = crate::service::ReseauService {
        dossier: espace.join("Reseau"),
        base,
    };
    let mut service = Service {
        configuration: crate::service::configuration_installation(
            &crate::service::InstallationService {
                nom: lieux.nom_service,
                affichage: "Accio PC",
                executable: &exe,
                moteur: &moteur,
                journal: &espace.join("Moteur/service.log"),
                reseau: Some(&reseau),
                canal: &canal,
                automatique: true,
            },
        ),
    };
    if paquet.manifeste().coordination_diffusion {
        service
            .configuration
            .launch_arguments
            .push("--coordination-diffusion-v1".into());
    }
    let programmes = crate::pare_feu::Programmes {
        moteur: moteur.join(if natif {
            "punktfunk-host.exe"
        } else {
            crate::config_moteur::EXECUTABLE
        }),
        compagnon: exe,
        pont: version.join("accio-pc-reseau.exe"),
        base,
    };
    let feu = PareFeu {
        regles: if natif {
            crate::pare_feu::regles_installation_natives(&programmes, lieux.essai)?
        } else {
            crate::pare_feu::regles_installation(&programmes, lieux.essai)?
        },
    };
    Ok((service, feu))
}

fn appliquer(
    lieux: &dossiers::Emplacements,
    etat: &mut Etat,
    paquet: &PaquetVerifie,
    installer: bool,
    supprimer: bool,
    precedent: Option<&mut reprise::Source>,
    suivre: &mut dyn FnMut(Progression),
) -> Result<(), String> {
    let versions = lieux.programmes.join("Versions");
    let version = versions.join(etat.sequence.to_string());
    let espace = espace_donnees(lieux, etat, installer)?;
    let moteur = version.join("engine");
    let exe = version.join("accio-pc.exe");
    let (mut service, mut feu) = execution(lieux, &version, &espace, etat.base, paquet)?;
    let editeurs = paquet
        .manifeste()
        .editeurs
        .as_ref()
        .ok_or("Certificats des pilotes absents.")?;
    let mut ecran = PiloteEcran {
        reprendre_essai: false,
        verificateur: exe.clone(),
        inf: version.join("pilotes/ecran/AccioVDD.inf"),
        catalogue: version.join("pilotes/ecran/AccioVDD.cat"),
        editeurs: editeurs.ecran.clone(),
        recu: versions.join("recu-ecran.json"),
    };
    let mut manette = PiloteManette {
        verificateur: exe.clone(),
        installateur: version.join("pilotes/manette/ViGEmBus.exe"),
        editeurs: editeurs.manette.clone(),
        recu: versions.join("recu-manette.json"),
    };
    // La source est authentifiée et son verrou de diffusion est détenu avant cette étape.
    // Une pose ordinaire ne prend jamais en charge un périphérique préexistant.
    if installer
        && precedent.is_some()
        && etat.certificat_alpha.is_some()
        && !etat.composants.iter().any(|r| r.composant == ecran.nom())
        && ecran.present()?
    {
        let courant = crate::ecran_virtuel::inf_ecran_au_repos()?.to_ascii_lowercase();
        ecran.reprendre_essai = ecran.publie_verifie()?.as_deref() != Some(&courant);
    }

    let mut donnees = dossiers::Donnees { racine: &espace };
    if !installer
        && !supprimer
        && donnees.present()?
        && etat
            .composants
            .iter()
            .any(|r| r.composant == donnees.nom() && r.termine)
    {
        conserver_base(&espace.join("Moteur"), etat.base)?;
    }
    let mut tache = super::tache::Tache::nouvelle(
        &version,
        lieux.essai,
        paquet.manifeste().source_mise_a_jour.is_some(),
    );
    let mut profil = super::profil::Profil {
        actif: paquet.manifeste().profil_nvidia,
        moteur: moteur.join(crate::config_moteur::EXECUTABLE),
        donnees: espace.join("Moteur"),
    };
    if installer {
        if !etat.composants.iter().any(|r| r.composant == profil.nom()) && profil.recu()?.is_some()
        {
            return Err("Reçu du profil graphique sans opération correspondante.".into());
        }
        for (nom, fichier) in [(ecran.nom(), &ecran.recu), (manette.nom(), &manette.recu)] {
            if !etat.composants.iter().any(|r| r.composant == nom) && existe(fichier)? {
                return Err(format!(
                    "Reçu de pilote sans opération correspondante : {nom}."
                ));
            }
        }
        if tache.active
            && !etat.composants.iter().any(|r| r.composant == tache.nom())
            && tache.present()?
        {
            return Err("Tâche de mise à jour déjà présente sans reçu du socle.".into());
        }
        for c in [&service as &dyn Composant, &feu] {
            if !etat.composants.iter().any(|r| r.composant == c.nom()) && c.present()? {
                return Err(format!(
                    "Composant déjà présent sans reçu du socle : {}.",
                    c.nom()
                ));
            }
        }
    }
    let nom_donnees = donnees.nom();
    let reprendre_donnees = installer
        && !etat.espace_cree
        && !etat.composants.iter().any(|r| r.composant == nom_donnees)
        && donnees.present()?;
    let mut plan: Vec<&mut dyn Composant> = vec![&mut donnees];
    let (der, mut racine, mut editeur);
    if let Some(empreinte) = &etat.certificat_alpha {
        use super::certificat_alpha::{CHEMIN, Certificat, verifier_consentement};
        verifier_consentement(paquet.manifeste(), empreinte)?;
        der = lire_borne(&version.join(CHEMIN), 16384)?;
        racine = Certificat {
            der: &der,
            racine: true,
        };
        editeur = Certificat {
            der: &der,
            racine: false,
        };
        plan.push(&mut racine);
        plan.push(&mut editeur);
    }
    plan.push(&mut ecran);
    plan.push(&mut manette);
    plan.push(&mut feu);
    plan.push(&mut profil);
    let mut transfert = reprise::Reprise {
        source: precedent,
        cible: &espace,
    };
    if transfert.source.is_some()
        || etat
            .composants
            .iter()
            .any(|r| r.composant == reprise::ETAPE)
    {
        plan.push(&mut transfert);
    }
    plan.push(&mut service);
    plan.push(&mut tache);
    let mut recus = etat.composants.clone();
    let mut garder = |recus: &[Recu]| {
        etat.composants = recus.to_vec();
        etat.garder(&versions.join("installation.json"))
    };
    if installer {
        crate::installation::installer(&mut plan, &mut recus, &mut garder, suivre)?;
        if reprendre_donnees {
            recus.push(Recu {
                composant: nom_donnees.into(),
                termine: true,
            });
            garder(&recus)?;
        }
        Ok(())
    } else {
        crate::installation::retirer(&mut plan, &mut recus, supprimer, &mut garder, suivre)
    }
}

fn retirer_si_vide(dossier: &Path) -> Result<(), String> {
    match std::fs::remove_dir(dossier) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::NotFound) => Ok(()),
        Err(e) => Err(format!("Retrait du dossier vide : {e}")),
    }
}

fn finir(
    lieux: &dossiers::Emplacements,
    etat: &mut Etat,
    retirer_espace: bool,
    paquet_connu: Option<&PaquetVerifie>,
) -> Result<(), String> {
    if !etat.composants.is_empty() {
        return Err("Retrait du socle incomplet : inventaire conservé.".into());
    }
    let versions = lieux.programmes.join("Versions");
    let inventaire = versions.join("installation.json");
    let version = versions.join(etat.sequence.to_string());
    let retrait = versions.join(format!("retrait-{}", etat.sequence));
    if existe(&versions.join(format!("preparation-{}", etat.sequence)))? {
        return Err("Copie interrompue : relancez l'installation avec le même paquet.".into());
    }
    if etat.version_creee {
        if existe(&version)? {
            if existe(&retrait)? {
                return Err("Deux dossiers pour la version en retrait.".into());
            }
            let a_relire;
            let paquet = match paquet_connu {
                Some(p) => p,
                None => {
                    a_relire = PaquetVerifie::ouvrir_installe(
                        &version,
                        crate::materiel::version_windows()?.build,
                    )?;
                    &a_relire
                }
            };
            paquet.verifier_version(&version)?;
            etat.retrait_version = true;
            etat.garder(&inventaire)?;
            std::fs::rename(&version, &retrait)
                .map_err(|e| format!("Préparation du retrait de la version : {e}"))?;
        }
        if existe(&retrait)? {
            if !etat.retrait_version {
                return Err("Dossier de retrait étranger : contenu conservé.".into());
            }
            fichiers::retirer_arbre(&versions, &retrait)?;
        }
    }
    if retirer_espace && existe(&lieux.donnees)? {
        crate::dossiers::proteger(&lieux.donnees, crate::dossiers::SYSTEME)?;
        let espace = lieux.donnees.join("Socle");
        if existe(&espace)? {
            crate::dossiers::proteger(&espace, crate::dossiers::SYSTEME)?;
            let marque = espace.join("propriete");
            if existe(&marque)? {
                fichiers::ordinaire(&marque, false)?;
                if lire_borne(&marque, 128)? != MARQUE {
                    return Err("Reçu des données étranger : contenu conservé.".into());
                }
                // Donnees a retiré ses propres arbres. Tout autre contenu reste en place.
                let contient_autre = std::fs::read_dir(&espace)
                    .map_err(|e| format!("Inventaire des données : {e}"))?
                    .try_fold(false, |autre, entree| {
                        entree.map(|e| autre || e.file_name() != "propriete")
                    })
                    .map_err(|e| format!("Entrée de données : {e}"))?;
                if !contient_autre {
                    std::fs::remove_file(marque)
                        .map_err(|e| format!("Retrait du reçu des données : {e}"))?;
                }
            }
            retirer_si_vide(&espace)?;
        }
        // Les anciens reçus prouvent aussi l’absence initiale des réglages si la racine était neuve.
        if etat.reglages_ecran_crees || etat.donnees_creees {
            fichiers::retirer_arbre(&lieux.donnees, &lieux.donnees.join("EcranVirtuel"))?;
        }
        if etat.donnees_creees {
            retirer_si_vide(&lieux.donnees)?;
        }
    }
    if etat.cache_cree {
        fichiers::retirer_arbre(&versions, &versions.join("Telechargements"))?;
    }
    std::fs::remove_file(inventaire).map_err(|e| format!("Retrait de l'inventaire : {e}"))?;
    if etat.versions_creees {
        retirer_si_vide(&versions)?;
    }
    if etat.programmes_crees {
        retirer_si_vide(&lieux.programmes)?;
    }
    Ok(())
}

/// Garder les verrous de la version et de la session native pendant la commande
/// d’administration. Seule la copie complète du paquet actif peut demander ce bail.
pub fn reserver_politique(source: &Path) -> Result<(), String> {
    use std::io::Read;
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _installation = verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let etat = Etat::lire(&versions.join("installation.json"))?;
    etat.verifier_installation_complete()?;
    if etat.retrait_pilote {
        return Err("Terminez d’abord la mise à jour du pilote.".into());
    }
    let windows = crate::materiel::version_windows()?.build;
    let actif =
        actualisation::version(&versions, etat.sequence, windows, crate::mises_a_jour::CLES)?;
    let paquet = PaquetVerifie::ouvrir(source, 0, Version::default(), windows)?;
    paquet.verifier_version(source)?;
    if paquet.ancien_format() || !paquet.manifeste().moteur_natif || actif.recu() != paquet.recu() {
        return Err("L’installateur ne correspond pas au service en cours.".into());
    }
    let moteur = espace_donnees(&lieux, &etat, false)?.join("Moteur");
    let _reservation = super::maintenance::reserver_natif(&moteur)?
        .ok_or("Diffusion en cours. Modification différée.")?;
    let mut sortie = std::io::stdout().lock();
    writeln!(sortie, "OK")
        .and_then(|_| sortie.flush())
        .map_err(|e| e.to_string())?;
    // La fin du tube hérité libère aussi la réservation en cas d’arrêt de l’assistant.
    let mut fin = [0u8; 1];
    std::io::stdin()
        .read(&mut fin)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// La copie de maintenance du compte peut être plus ancienne que le service.
/// Aucun chemin ni numéro de version n’est accepté depuis le compte.
pub fn retablir_service() -> Result<(), String> {
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _installation = verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    fichiers::ordinaire(&lieux.programmes, true)?;
    fichiers::ordinaire(&versions, true)?;
    let etat = Etat::lire(&versions.join("installation.json"))?;
    etat.verifier_installation_complete()?;
    if etat.retrait_pilote || etat.reprise_essai {
        return Err("Terminez d’abord la maintenance en cours.".into());
    }
    let version = versions.join(etat.sequence.to_string());
    fichiers::ordinaire(&version, true)?;
    let actif = actualisation::version(
        &versions,
        etat.sequence,
        crate::materiel::version_windows()?.build,
        crate::mises_a_jour::CLES,
    )?;
    if actif.ancien_format() || !actif.manifeste().moteur_natif {
        return Err("La réparation exige la version native et les deux signatures.".into());
    }
    verifier_profil(&lieux.donnees)?;
    let espace = espace_donnees(&lieux, &etat, false)?;
    let (service, _) = execution(&lieux, &version, &espace, etat.base, &actif)?;
    let reservation = super::maintenance::reserver_natif(&espace.join("Moteur"))?
        .ok_or("Diffusion en cours. Réparation différée.")?;
    service.retablir(&reservation)
}

pub fn installer(source: &Path, suivre: &mut dyn FnMut(Progression)) -> Result<(), String> {
    installer_avec_consentement(source, None, suivre)
}

pub fn installer_avec_consentement(
    source: &Path,
    empreinte: Option<&str>,
    suivre: &mut dyn FnMut(Progression),
) -> Result<(), String> {
    let paquet = PaquetVerifie::ouvrir(
        source,
        0,
        Version::default(),
        crate::materiel::version_windows()?.build,
    )?;
    installer_verifie(
        source,
        &paquet,
        &dossiers::Emplacements::systeme(false)?,
        empreinte,
        suivre,
    )
}

// Le service peut démarrer avant la première connexion Windows. Contrôler le
// profil conservé avant les pilotes, même si aucun moteur n’est encore lancé.
fn verifier_profil(donnees: &Path) -> Result<(), String> {
    let socle = donnees.join("Socle");
    let moteur = socle.join("Moteur");
    for dossier in [donnees, socle.as_path(), moteur.as_path()] {
        if !existe(dossier)? {
            return Ok(());
        }
        fichiers::ordinaire(dossier, true)?;
    }
    let recu = socle.join("propriete");
    fichiers::ordinaire(&recu, false)?;
    if lire_borne(&recu, 128)? != MARQUE {
        return Err("Dossier de données étranger.".into());
    }
    let profil = moteur.join("Punktfunk");
    if existe(&profil)? {
        return fichiers::ordinaire(&profil, true);
    }
    crate::service::source_du_profil(&moteur)
        .and_then(|source| crate::moteur::migration_native::verifier_source(&source))
        .map_err(|e| format!("Reprise du profil impossible : {e}"))
}

pub(crate) fn installer_verifie(
    source: &Path,
    paquet: &PaquetVerifie,
    lieux: &dossiers::Emplacements,
    consentement: Option<&str>,
    suivre: &mut dyn FnMut(Progression),
) -> Result<(), String> {
    if let Some(empreinte) = consentement {
        super::certificat_alpha::verifier_consentement(paquet.manifeste(), empreinte)?;
    }
    let _verrou = verrou_assistant(lieux)?;
    let versions = lieux.programmes.join("Versions");
    let inventaire = versions.join("installation.json");
    if paquet.manifeste().moteur_natif {
        verifier_profil(&lieux.donnees)?;
    }
    let programmes_crees = !existe(&lieux.programmes)?;
    if !programmes_crees {
        fichiers::ordinaire(&lieux.programmes, true)?;
    }
    let versions_creees = !existe(&versions)?;
    if !versions_creees {
        fichiers::ordinaire(&versions, true)?;
    }
    let sequence = paquet.manifeste().sequence;
    let nouvelle = !existe(&inventaire)?;
    let mut precedent = if nouvelle && paquet.manifeste().moteur_natif {
        reprise::Source::detecter(lieux, false)
            .map_err(|e| format!("Reprise du profil impossible : {e}"))?
    } else {
        None
    };
    let conservee = if nouvelle && paquet.manifeste().moteur_natif {
        base_conservee(&lieux.donnees.join("Socle/Moteur"))?
    } else {
        None
    };
    if let Some(port) = conservee
        && !crate::ports::pris(port).is_empty()
    {
        return Err("Les ports de ce compte sont occupés. Fermez le programme en conflit.".into());
    }
    crate::dossiers::proteger(&lieux.programmes, dossiers::PROGRAMMES)?;
    crate::dossiers::proteger(&versions, crate::dossiers::SYSTEME)?;
    let mut etat = if nouvelle {
        let base = if precedent.is_some() {
            reprise::BASE
        } else if let Some(base) = conservee {
            base
        } else {
            crate::ports::choisir().ok_or("Aucune plage de ports libre.")?
        };
        let mut etat = Etat::nouveau(
            sequence,
            base,
            programmes_crees,
            versions_creees,
            !existe(&lieux.donnees)?,
        );
        etat.reprise_essai = precedent.is_some();
        etat.certificat_alpha = consentement.map(str::to_ascii_lowercase);
        etat.reglages_ecran_crees = !existe(&lieux.donnees.join("EcranVirtuel"))?;
        etat.version_creee = !existe(&versions.join(sequence.to_string()))?;
        etat.espace_cree = !existe(&lieux.donnees.join("Socle"))?;
        etat.garder(&inventaire)?;
        etat
    } else {
        Etat::lire(&inventaire)?
    };
    if !nouvelle && etat.reprise_essai {
        etat.reprise_possible(sequence)?;
        let ancien = reprise::Source::detecter(lieux, true)
            .map_err(|e| format!("Reprise du profil impossible : {e}"))?
            .ok_or("Reprise du profil impossible : service d’essai indisponible.")?;
        precedent = Some(ancien);
    }
    renouvellement::reprendre_retrait(lieux, &mut etat)?;
    if etat.sequence != sequence {
        actualisation::depuis_installateur(lieux, source, paquet, &etat, consentement)?;
        return Ok(());
    }
    if let Some(empreinte) = consentement
        && !etat
            .certificat_alpha
            .as_ref()
            .is_some_and(|c| c.eq_ignore_ascii_case(empreinte))
    {
        return Err("Le consentement ne correspond pas à cette installation.".into());
    }
    if etat.retrait_version || etat.transition.is_some() {
        return Err("Une opération précédente doit être terminée avant la réparation.".into());
    }
    let resultat = paquet
        .preparer_version(source, &versions)
        .and_then(|version| {
            // Le processus du presse-papiers de la session doit pouvoir ouvrir sa copie vérifiée.
            crate::dossiers::appliquer(&version, dossiers::PROGRAMMES)?;
            appliquer(
                lieux,
                &mut etat,
                paquet,
                true,
                false,
                precedent.as_mut(),
                suivre,
            )
        });
    if let Err(erreur) = resultat {
        if nouvelle && etat.composants.is_empty() {
            let retirer_espace = etat.espace_cree;
            finir(lieux, &mut etat, retirer_espace, Some(paquet))
                .map_err(|e| format!("{erreur} Annulation du socle : {e}"))?;
        }
        return Err(erreur);
    }
    if etat.reprise_essai {
        etat.verifier_installation_complete()?;
        etat.reprise_essai = false;
        etat.garder(&inventaire)?;
    }
    Ok(())
}

pub fn retirer(supprimer_donnees: bool, suivre: &mut dyn FnMut(Progression)) -> Result<(), String> {
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _verrou = verrou_assistant(&lieux)?;
    if !existe(&lieux.programmes)? {
        return Ok(());
    }
    crate::dossiers::proteger(&lieux.programmes, dossiers::PROGRAMMES)?;
    let versions = lieux.programmes.join("Versions");
    if !existe(&versions)? {
        return Ok(());
    }
    crate::dossiers::proteger(&versions, crate::dossiers::SYSTEME)?;
    let inventaire = versions.join("installation.json");
    if !existe(&inventaire)? {
        return Ok(());
    }
    let mut etat = Etat::lire(&inventaire)?;
    if etat.transition.is_some() {
        return Err("Bascule en attente : terminez sa reprise avant le retrait.".into());
    }
    renouvellement::reprendre_retrait(&lieux, &mut etat)?;
    actualisation::nettoyer(
        &versions,
        &mut etat,
        crate::materiel::version_windows()?.build,
        crate::mises_a_jour::CLES,
    )?;
    if !etat.composants.is_empty() {
        let version = versions.join(etat.sequence.to_string());
        let paquet =
            PaquetVerifie::ouvrir_installe(&version, crate::materiel::version_windows()?.build)?;
        paquet.verifier_version(&version)?;
        appliquer(
            &lieux,
            &mut etat,
            &paquet,
            false,
            supprimer_donnees,
            None,
            suivre,
        )?;
    }
    finir(&lieux, &mut etat, supprimer_donnees, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attendre_la_maintenance_sans_supprimer_son_verrou() -> Result<(), String> {
        let chemin = std::env::temp_dir().join(format!(
            "accio-test-maintenance-{}.lock",
            std::process::id()
        ));
        let garde = prendre_verrou(&chemin, Duration::ZERO)?;
        assert!(prendre_verrou(&chemin, Duration::from_millis(10)).is_err());
        assert!(chemin.is_file());
        let fin = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(garde);
        });
        let suivant = prendre_verrou(&chemin, Duration::from_secs(3))?;
        fin.join()
            .map_err(|_| "Fin de la maintenance interrompue")?;
        drop(suivant);
        assert!(!chemin.exists());
        Ok(())
    }
    #[test]
    fn ne_pas_superposer_deux_services_apres_un_retour_incomplet() {
        let mut etat = Etat::nouveau(12, reprise::BASE, true, true, false);
        etat.espace_cree = true;
        etat.reprise_essai = true;
        etat.composants.push(Recu {
            composant: "données".into(),
            termine: true,
        });
        assert!(etat.reprise_possible(12).is_ok());
        assert!(etat.reprise_possible(13).is_err());
        for nom in [reprise::ETAPE, "service"] {
            etat.composants.push(Recu {
                composant: nom.into(),
                termine: true,
            });
            assert!(etat.reprise_possible(12).is_err());
            etat.composants.pop();
        }
        etat.espace_cree = false;
        assert!(etat.reprise_possible(12).is_err());
    }

    #[test]
    fn conserver_la_plage_sans_accepter_de_port_arbitraire() -> Result<(), String> {
        let dossier = std::env::temp_dir().join(format!("accio-base-{}", std::process::id()));
        std::fs::create_dir(&dossier).expect("dossier neuf");
        assert_eq!(base_conservee(&dossier)?, None);
        conserver_base(&dossier, reprise::BASE)?;
        conserver_base(&dossier, reprise::BASE)?;
        assert!(conserver_base(&dossier, crate::ports::PORT_DEFAUT).is_err());
        assert_eq!(base_conservee(&dossier)?, Some(reprise::BASE));
        std::fs::write(dossier.join(BASE_CONSERVEE), b"1").expect("altération");
        assert!(base_conservee(&dossier).is_err());
        std::fs::remove_dir_all(&dossier).expect("nettoyage");
        Ok(())
    }

    #[test]
    fn profil_sans_registre_preserve_avant_les_pilotes() -> Result<(), String> {
        let racine =
            std::env::temp_dir().join(format!("accio-reprise-profil-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier neuf");
        let socle = racine.join("Socle");
        let moteur = socle.join("Moteur");
        std::fs::create_dir_all(&moteur).expect("profil");
        std::fs::write(socle.join("propriete"), MARQUE).expect("reçu");
        verifier_profil(&racine)?;
        let certificat = moteur.join(crate::config_moteur::CERTIFICAT);
        std::fs::write(&certificat, b"temoin").expect("identité");
        assert!(
            verifier_profil(&racine)
                .expect_err("identité orpheline")
                .contains("sans registre")
        );
        assert!(!moteur.join("Punktfunk").exists());
        assert_eq!(std::fs::read(&certificat).expect("conservé"), b"temoin");
        let etat = moteur.join(crate::config_moteur::FICHIER_ETAT);
        std::fs::write(&etat, b"{}").expect("registre incomplet");
        assert!(verifier_profil(&racine).is_err());
        std::fs::write(etat, br#"{"root":{"named_devices":[]}}"#).expect("registre vide");
        verifier_profil(&racine)?;
        std::fs::remove_dir_all(&racine).expect("nettoyage");
        Ok(())
    }

    #[test]
    fn reprendre_un_retrait_interrompu_et_conserver_une_version_preparee_a_part() {
        let racine = std::env::temp_dir().join(format!("accio-fin-retrait-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let lieux = dossiers::Emplacements {
            programmes: racine.join("programmes"),
            donnees: racine.join("donnees"),
            nom_service: "Essai",
            essai: true,
        };
        let versions = lieux.programmes.join("Versions");
        std::fs::create_dir_all(&versions).expect("versions");
        let retrait = versions.join("retrait-7");
        std::fs::create_dir(&retrait).expect("retrait interrompu");
        std::fs::write(retrait.join("moteur.dll"), b"partiel").expect("trace");
        let autre = versions.join("8");
        std::fs::create_dir(&autre).expect("version conservée");
        let mut etat = Etat::nouveau(7, 48989, true, true, false);
        etat.version_creee = true;
        etat.garder(&versions.join("installation.json"))
            .expect("reçu");
        let cache = versions.join("Telechargements");
        std::fs::create_dir(&cache).unwrap();
        assert!(cache_telechargement(&versions).is_err());
        assert!(cache.is_dir());
        std::fs::remove_dir(&cache).unwrap();
        assert_eq!(cache_telechargement(&versions).unwrap(), cache);
        etat = Etat::lire(&versions.join("installation.json")).unwrap();
        assert!(etat.cache_cree);
        std::fs::write(cache.join("brouillon"), b"partiel").unwrap();
        assert!(finir(&lieux, &mut etat, false, None).is_err());
        assert!(retrait.exists());
        etat.retrait_version = true;
        finir(&lieux, &mut etat, false, None).expect("reprise");
        assert!(!retrait.exists());
        assert!(!cache.exists());
        assert!(!versions.join("installation.json").exists());
        assert!(autre.exists());
        std::fs::remove_dir_all(racine).expect("nettoyage");
    }

    #[test]
    fn le_recu_persiste_la_sequence_la_base_et_les_composants() {
        let racine = std::env::temp_dir().join(format!("accio-recu-socle-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let fichier = racine.join("installation.json");
        let mut etat = Etat::nouveau(7, 48989, true, true, true);
        etat.composants.push(crate::installation::Recu {
            composant: "service".into(),
            termine: false,
        });
        etat.garder(&fichier).expect("écriture");
        let relu = Etat::lire(&fichier).expect("lecture");
        assert_eq!(relu, etat);
        etat.sequence = 0;
        etat.garder(&fichier).expect("écriture de test");
        assert!(Etat::lire(&fichier).is_err());
        etat.sequence = 7;
        etat.base = 65535;
        etat.garder(&fichier).expect("écriture de test");
        assert!(Etat::lire(&fichier).is_err());
        std::fs::remove_file(fichier).expect("nettoyage");
        std::fs::remove_dir(racine).expect("nettoyage");
    }
}
