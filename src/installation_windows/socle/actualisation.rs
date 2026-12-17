//! Activation d'un paquet du cache privé et reprise d'une transaction sous le verrou du socle.
use super::{
    Etat, PaquetVerifie, Transition, Version, dossiers, espace_donnees, execution, existe,
    fichiers, verrou,
};
use crate::mises_a_jour::{Manifeste, Origine};
use accio_pc_securite::publication::ClesPublication;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Offre {
    pub version: String,
    pub nouvelle: Option<String>,
    pub obligatoire: bool,
    pub erreur: bool,
    pub installation: bool,
    pub preparation: bool,
    /// Seule une version dont la bascule est terminée peut mettre à jour le compte.
    pub sequence_compte: Option<u64>,
}

impl Offre {
    // Sans reçu lisible, le service ne peut pas exclure une mise à jour obligatoire.
    pub(crate) fn indisponible() -> Self {
        Self {
            version: String::new(),
            nouvelle: None,
            obligatoire: true,
            erreur: true,
            installation: false,
            preparation: false,
            sequence_compte: None,
        }
    }
}

fn numero(Version(a, b, c): Version) -> String {
    format!("{a}.{b}.{c}")
}

/// Uniquement le socle installé. Aucune adresse, clé ni donnée personnelle sur le tube.
pub fn offre_installee() -> Result<Option<Offre>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let version = exe.parent().ok_or("Emplacement du service inconnu.")?;
    let lieux = dossiers::Emplacements::systeme(false)?;
    let versions = lieux.programmes.join("Versions");
    if version.parent() != Some(&versions) {
        return Ok(None);
    }
    let windows = crate::materiel::version_windows()?.build;
    // Le verrou disparaît à la sortie du processus, même en cas d’arrêt brutal.
    // Le lire avant le reçu pour ne pas prendre une fin normale pour un abandon.
    let verrouille = existe(&super::chemin_verrou(&lieux.programmes))?;
    let etat = Etat::lire(&versions.join("installation.json"))?;
    let mut offre = offre_dans(
        version,
        &versions,
        windows,
        crate::mises_a_jour::CLES,
        etat.refusee,
    )?;
    appliquer_transition(&mut offre, &etat, version, &versions, verrouille);
    Ok(Some(offre))
}

fn appliquer_transition(
    offre: &mut Offre,
    etat: &Etat,
    version: &Path,
    versions: &Path,
    verrouille: bool,
) {
    // Le service cible démarre avant la confirmation du nouveau reçu. Tant que
    // le socle travaille, même un moteur prêt ne doit pas rouvrir l’accueil.
    if let Some(t) = &etat.transition
        && t.bascule_commencee
        && version == versions.join(t.sequence.to_string())
    {
        offre.installation = verrouille;
        offre.erreur |= !verrouille;
    } else if etat.verifier_installation_complete().is_ok()
        && version == versions.join(etat.sequence.to_string())
    {
        offre.sequence_compte = Some(etat.sequence);
    }
}

fn offre_dans(
    version: &Path,
    versions: &Path,
    windows: u32,
    cles: ClesPublication<'_>,
    refusee: u64,
) -> Result<Offre, String> {
    let actif = crate::mises_a_jour::lire_manifeste_depuis(
        version,
        cles,
        Origine::Installe,
        0,
        Version::default(),
        windows,
    )?;
    let m = actif.manifeste();
    if version != versions.join(m.sequence.to_string()) {
        return Err("Séquence du service incorrecte.".into());
    }
    let cache = versions.join("Telechargements");
    let mut offre = Offre {
        version: numero(m.version),
        nouvelle: None,
        obligatoire: false,
        erreur: false,
        installation: false,
        preparation: false,
        sequence_compte: None,
    };
    if existe(&cache)? {
        fichiers::ordinaire(&cache, true)?;
        if existe(&cache.join("dernier-manifeste"))? {
            let paquet = PaquetVerifie::lire_recu(&cache, cles, windows)?;
            if !paquet.ancien_format() && paquet.manifeste().sequence > m.sequence {
                let nouveau = paquet.manifeste();
                if nouveau.source_mise_a_jour != m.source_mise_a_jour {
                    return Err("Le reçu provient d’un autre canal de mise à jour.".into());
                }
                if nouveau.version < m.version {
                    return Err("Version antérieure dans le cache.".into());
                }
                // Le reçu signé impose immédiatement le minimum, même après une coupure.
                // Seul le renommage final de la préparation rend l’activation possible.
                offre.obligatoire = nouveau.obligatoire_pour(m.version);
                // Après un retour arrière, garder le minimum signé. Le bouton
                // « Réessayer » doit rechercher une correction, sans réactiver ce paquet.
                if nouveau.sequence <= refusee {
                    offre.erreur = true;
                    return Ok(offre);
                }
                let cible = cache.join(nouveau.sequence.to_string());
                if existe(&cible)? {
                    fichiers::ordinaire(&cible, true)?;
                    offre.nouvelle = Some(numero(nouveau.version));
                } else {
                    offre.preparation = existe(&cache.join("preparation.lock"))?;
                    offre.erreur = !offre.preparation;
                }
            }
        }
    }
    Ok(offre)
}

fn pilotes_compatibles(actif: &Manifeste, futur: &Manifeste) -> bool {
    let pilotes = |m: &Manifeste| {
        m.fichiers
            .iter()
            .filter(|f| f.chemin.to_ascii_lowercase().starts_with("pilotes/"))
            .map(|f| (f.chemin.to_ascii_lowercase(), f.sha256.to_ascii_lowercase()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    (actif.moteur_natif || (actif.coordination_diffusion && futur.coordination_diffusion))
        && actif.moteur_natif == futur.moteur_natif
        && actif.source_mise_a_jour.is_some() == futur.source_mise_a_jour.is_some()
        && actif.profil_nvidia == futur.profil_nvidia
        && pilotes(actif) == pilotes(futur)
        && actif.editeurs == futur.editeurs
}

pub(super) fn version(
    versions: &Path,
    sequence: u64,
    windows: u32,
    cles: ClesPublication<'_>,
) -> Result<PaquetVerifie, String> {
    let dossier = versions.join(sequence.to_string());
    let paquet = crate::mises_a_jour::verifier_paquet_avec_cle(
        &dossier,
        cles,
        Origine::Installe,
        0,
        Version::default(),
        windows,
    )?;
    if paquet.manifeste().sequence != sequence {
        return Err("Séquence incohérente dans le dossier de version.".into());
    }
    paquet.verifier_version(&dossier)?;
    Ok(paquet)
}

pub(super) fn nettoyer(
    versions: &Path,
    etat: &mut Etat,
    windows: u32,
    cles: ClesPublication<'_>,
) -> Result<(), String> {
    if etat.retrait_pilote {
        return Err("Terminez le renouvellement du pilote avec l’installateur.".into());
    }
    let Some(n) = etat.nettoyage else {
        return Ok(());
    };
    if n == 0 || n == etat.sequence {
        return Err("Reçu de retrait de version incohérent.".into());
    }
    let source = versions.join(n.to_string());
    let retrait = versions.join(format!("obsolete-{n}"));
    if existe(&source)? {
        if existe(&retrait)? {
            return Err("Dossier de nettoyage déjà occupé.".into());
        }
        version(versions, n, windows, cles)?;
        std::fs::rename(&source, &retrait)
            .map_err(|e| format!("Préparation du nettoyage de version : {e}"))?;
    }
    fichiers::retirer_arbre(versions, &retrait)?;
    etat.nettoyage = None;
    etat.garder(&versions.join("installation.json"))
}

/// La version active reste l'ancienne jusqu'à la confirmation du démarrage par Windows.
pub fn activer() -> Result<&'static str, String> {
    let lieux = dossiers::Emplacements::systeme(false)?;
    activer_dans(&lieux, crate::mises_a_jour::CLES)
}

/// La bascule doit survivre à l'arrêt du service. Aucun chemin ou argument
/// fourni par l'interface n'est transmis au processus système.
pub(crate) fn lancer_activation() -> Result<std::process::Child, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let offre = offre_installee()?.ok_or("Socle non installé.")?;
    if offre.nouvelle.is_none() {
        return Err("Aucun paquet disponible.".into());
    }
    Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["socle", "activer"])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Activation de la version : {e}"))
}

pub(crate) fn rechercher(progression: impl FnMut(u8)) -> Result<&'static str, String> {
    recevoir(false, false, progression)
}

/// Propose sur ce seul PC un paquet signé, sans le publier ni lancer l’activation.
/// Le service relit le reçu et contrôle de nouveau le contenu au clic sur Installer.
pub fn proposer_locale(source: &Path) -> Result<&'static str, String> {
    let lieux = dossiers::Emplacements::systeme(false)?;
    let _installation = verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let etat = Etat::lire(&versions.join("installation.json"))?;
    etat.verifier_installation_complete()?;
    let espace = espace_donnees(&lieux, &etat, false)?;
    let _garde = crate::installation_windows::maintenance::reserver_natif(&espace.join("Moteur"))?
        .ok_or("Une session est en cours.")?;
    let windows = crate::materiel::version_windows()?.build;
    let cles = crate::mises_a_jour::CLES;
    let courant = version(&versions, etat.sequence, windows, cles)?;
    let cache = super::cache_telechargement(&versions)?;
    proposer_dans(
        source,
        courant.manifeste(),
        etat.refusee,
        &cache,
        windows,
        cles,
    )?;
    Ok("Mise à jour locale vérifiée. Installation disponible dans le compagnon.")
}

fn proposer_dans(
    source: &Path,
    actif: &Manifeste,
    refusee: u64,
    cache: &Path,
    windows: u32,
    cles: ClesPublication<'_>,
) -> Result<(), String> {
    let paquet = crate::mises_a_jour::verifier_paquet_avec_cle(
        source,
        cles,
        Origine::Paquet,
        actif.sequence.max(refusee),
        actif.version,
        windows,
    )?;
    let futur = paquet.manifeste();
    if paquet.ancien_format()
        || !actif.moteur_natif
        || !pilotes_compatibles(actif, futur)
        || futur.source_mise_a_jour != actif.source_mise_a_jour
        || futur.version <= actif.version
        || futur.obligatoire_pour(actif.version)
    {
        return Err("Une version facultative plus récente avec le même canal et les mêmes pilotes est requise.".into());
    }
    if existe(&cache.join("dernier-manifeste"))? {
        let recu = PaquetVerifie::lire_recu(cache, cles, windows)?;
        if recu.manifeste().sequence > actif.sequence.max(refusee) && recu.recu() != paquet.recu() {
            return Err("Une autre mise à jour est déjà proposée.".into());
        }
        if recu.manifeste().obligatoire_pour(actif.version) {
            return Err("Une version obligatoire est attendue.".into());
        }
    }
    // Le service ne doit jamais annoncer une offre locale partiellement copiée.
    paquet.preparer_version(source, cache)?;
    crate::mises_a_jour::telechargement::memoriser(cache, &paquet, cles, windows)
}

pub fn synchroniser(essai: bool) -> Result<&'static str, String> {
    recevoir(essai, true, |_| {})
}

fn recevoir(
    essai: bool,
    automatique: bool,
    progression: impl FnMut(u8),
) -> Result<&'static str, String> {
    let lieux = dossiers::Emplacements::systeme(essai)?;
    let _installation = verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let inventaire = versions.join("installation.json");
    let mut etat = Etat::lire(&inventaire)?;
    let cles = crate::mises_a_jour::CLES;
    if etat.transition.is_some() {
        // Une simple recherche du bureau ne doit jamais arrêter son propre service.
        if !automatique {
            return Ok("Reprise disponible.");
        }
        return activer_sous_verrou(&lieux, cles);
    }
    let windows = crate::materiel::version_windows()?.build;
    etat.verifier_installation_complete()?;
    let sequence = etat.sequence;
    let espace = espace_donnees(&lieux, &etat, false)?;
    if crate::installation_windows::maintenance::reserver(&espace.join("Moteur"))?.is_none() {
        return Ok("Diffusion en cours. Vérification différée.");
    }
    nettoyer(&versions, &mut etat, windows, cles)?;
    let courant = version(&versions, sequence, windows, cles)?;
    let numero = courant.manifeste().version;
    let cache = super::cache_telechargement(&versions)?;
    let dossier = versions.join(sequence.to_string());
    let obtenu = crate::mises_a_jour::telechargement::depuis_installation(
        &courant,
        &dossier,
        &cache,
        etat.refusee,
        windows,
        cles,
        progression,
    )?;
    if obtenu == dossier {
        return Ok("Version déjà active.");
    }
    let recu = PaquetVerifie::lire_recu(&cache, cles, windows)?;
    if !automatique {
        return Ok("Mise à jour vérifiée.");
    }
    if !recu.manifeste().obligatoire_pour(numero)
        && !crate::coeur::mises_automatiques(&espace.join("Moteur"))?
    {
        return Ok("Mise à jour facultative disponible.");
    }
    activer_sous_verrou(&lieux, cles)
}

fn activer_dans(
    lieux: &dossiers::Emplacements,
    cles: ClesPublication<'_>,
) -> Result<&'static str, String> {
    let _installation = verrou(lieux)?;
    activer_sous_verrou(lieux, cles)
}

/// Même reçu et même transaction que le téléchargement. L'appelant détient le verrou du socle.
pub(super) fn depuis_installateur(
    lieux: &dossiers::Emplacements,
    source: &Path,
    paquet: &PaquetVerifie,
    etat: &Etat,
    accord: Option<&str>,
) -> Result<(), String> {
    let versions = lieux.programmes.join("Versions");
    let windows = crate::materiel::version_windows()?.build;
    let cles = crate::mises_a_jour::CLES;
    let courant = version(&versions, etat.sequence, windows, cles)?;
    let m = paquet.manifeste();
    if paquet.ancien_format()
        || m.sequence <= etat.sequence.max(etat.refusee)
        || m.version < courant.manifeste().version
    {
        return Err("Mise à niveau ancienne ou déjà refusée.".into());
    }
    if !pilotes_compatibles(courant.manifeste(), m) {
        super::renouvellement::autoriser(courant.manifeste(), m, etat, accord)?;
    } else if let Some(empreinte) = accord
        && !etat
            .certificat_alpha
            .as_ref()
            .is_some_and(|c| c.eq_ignore_ascii_case(empreinte))
    {
        return Err("Le consentement ne correspond pas à cette installation.".into());
    }
    if let Some(t) = &etat.transition {
        if t.sequence != m.sequence {
            return Err("Une autre mise à jour est en cours.".into());
        }
        let recu = PaquetVerifie::lire_recu(&versions.join("Telechargements"), cles, windows)?;
        if recu.recu() != paquet.recu() {
            return Err("Le paquet de reprise diffère du reçu.".into());
        }
    } else {
        etat.verifier_installation_complete()?;
        let cache = super::cache_telechargement(&versions)?;
        crate::mises_a_jour::telechargement::memoriser(&cache, paquet, cles, windows)?;
        paquet.preparer_version(source, &cache)?;
    }
    let resultat = activer_avec_accord(lieux, cles, Some((paquet, accord)))?;
    let apres = Etat::lire(&versions.join("installation.json"))?;
    if apres.sequence != m.sequence || apres.transition.is_some() {
        return Err(resultat.into());
    }
    Ok(())
}

fn activer_sous_verrou(
    lieux: &dossiers::Emplacements,
    cles: ClesPublication<'_>,
) -> Result<&'static str, String> {
    activer_avec_accord(lieux, cles, None)
}

fn activer_avec_accord(
    lieux: &dossiers::Emplacements,
    cles: ClesPublication<'_>,
    installateur: Option<(&PaquetVerifie, Option<&str>)>,
) -> Result<&'static str, String> {
    let versions = lieux.programmes.join("Versions");
    let inventaire = versions.join("installation.json");
    let mut etat = Etat::lire(&inventaire)?;
    if !etat.cache_cree
        || etat.retrait_version
        || etat.composants.iter().any(|r| !r.termine)
        || ["service", "pare-feu"]
            .iter()
            .any(|nom| !etat.composants.iter().any(|r| r.composant == *nom))
    {
        return Err("Le socle installé et son cache de mise à jour sont requis.".into());
    }
    let windows = crate::materiel::version_windows()?.build;
    nettoyer(&versions, &mut etat, windows, cles)?;
    let ancienne = version(&versions, etat.sequence, windows, cles)?;
    let cache = versions.join("Telechargements");
    fichiers::ordinaire(&cache, true)?;
    let nouvelle = PaquetVerifie::lire_recu(&cache, cles, windows)?;
    // Seule la mise à niveau explicite par l’EXE peut changer de canal.
    // Le reçu doit alors être exactement celui du paquet présenté à l’utilisateur.
    let accord = match installateur {
        Some((paquet, accord)) if paquet.recu() == nouvelle.recu() => accord,
        Some(_) => return Err("Le reçu diffère du paquet de l’installateur.".into()),
        None if ancienne.manifeste().source_mise_a_jour
            != nouvelle.manifeste().source_mise_a_jour =>
        {
            return Err("Le changement de canal nécessite l’installateur.".into());
        }
        None => None,
    };
    let sequence = nouvelle.manifeste().sequence;
    if sequence == etat.sequence && etat.transition.is_none() {
        nouvelle.verifier_version(&versions.join(sequence.to_string()))?;
        return Ok("Version déjà active.");
    }
    // Un reçu de l'ancien format ne sert qu'à l'historique : jamais à activer une version.
    if nouvelle.ancien_format() {
        return Err(
            "Version reçue sans signature ML-DSA-87 : activation refusée. Téléchargez-la à nouveau."
                .into(),
        );
    }
    if sequence <= etat.sequence
        || sequence <= etat.refusee
        || nouvelle.manifeste().version < ancienne.manifeste().version
    {
        return Err("Séquence ancienne ou déjà refusée par le service.".into());
    }
    let renouveler = !pilotes_compatibles(ancienne.manifeste(), nouvelle.manifeste());
    if renouveler {
        super::renouvellement::autoriser(
            ancienne.manifeste(),
            nouvelle.manifeste(),
            &etat,
            accord,
        )?;
    }
    let source = cache.join(sequence.to_string());
    let cible = versions.join(sequence.to_string());
    let espace = espace_donnees(lieux, &etat, false)?;
    let (service, pare_feu) = execution(
        lieux,
        &versions.join(etat.sequence.to_string()),
        &espace,
        etat.base,
        &ancienne,
    )?;
    let (candidate, futur) = execution(lieux, &cible, &espace, etat.base, &nouvelle)?;
    let transition = match &etat.transition {
        Some(t) if t.sequence == sequence => t.clone(),
        Some(_) => return Err("Le dernier manifeste diffère de la bascule interrompue.".into()),
        None => {
            nouvelle.verifier_version(&source)?;
            if existe(&versions.join(format!("obsolete-{sequence}")))?
                || existe(&versions.join(format!("obsolete-{}", etat.sequence)))?
            {
                return Err("Dossier de nettoyage étranger : mise à jour refusée.".into());
            }
            let t = Transition {
                sequence,
                creee: !existe(&cible)?,
                bascule_commencee: false,
            };
            if !t.creee {
                nouvelle.verifier_version(&cible)?;
            }
            etat.transition = Some(t.clone());
            etat.garder(&inventaire)?;
            t
        }
    };
    if transition.bascule_commencee {
        nouvelle.verifier_version(&cible)?;
    } else {
        nouvelle.preparer_version(&source, &versions)?;
        crate::dossiers::appliquer(&cible, dossiers::PROGRAMMES)?;
    }
    let moteur = espace.join("Moteur");
    let reservation = if ancienne.manifeste().moteur_natif {
        crate::installation_windows::maintenance::reserver_natif(&moteur)?
    } else {
        crate::installation_windows::maintenance::reserver(&moteur)?
    };
    let Some(reservation) = reservation else {
        return Ok("Diffusion en cours. Version en attente.");
    };
    let rotation = if renouveler {
        Some(super::renouvellement::Rotation::ouvrir(
            &versions,
            ancienne.manifeste(),
            nouvelle.manifeste(),
            &reservation,
            transition.bascule_commencee,
        )?)
    } else {
        None
    };
    if !transition.bascule_commencee {
        etat.transition = Some(Transition {
            bascule_commencee: true,
            ..transition.clone()
        });
        etat.garder(&inventaire)?;
    }
    let annuler_pilote = |erreur: String| -> String {
        if let Some(r) = &rotation
            && let Err(e) = r.annuler()
        {
            return format!("{erreur} Rétablissement du pilote à reprendre : {e}");
        }
        erreur
    };
    if let Some(r) = &rotation {
        if transition.bascule_commencee {
            r.annuler()?;
        } else if let Err(erreur) = r.appliquer() {
            // Le service n’a pas encore changé. Après un retour complet, une panne
            // locale ne doit pas interdire définitivement ce paquet signé.
            r.annuler()
                .map_err(|e| format!("{erreur} Rétablissement du pilote à reprendre : {e}"))?;
            etat.transition = None;
            etat.nettoyage = transition.creee.then_some(sequence);
            etat.garder(&inventaire)?;
            return Err(format!("{erreur} Pilote précédent rétabli."));
        }
    }
    service
        .basculer(
            &candidate.configuration,
            &pare_feu.regles,
            &futur.regles,
            &reservation,
            transition.bascule_commencee,
        )
        .map_err(annuler_pilote)?;
    let tache = |v: u64, actif| {
        crate::installation_windows::tache::Tache::nouvelle(
            &versions.join(v.to_string()),
            lieux.essai,
            actif,
        )
    };
    let avant = tache(
        etat.sequence,
        ancienne.manifeste().source_mise_a_jour.is_some(),
    );
    let apres = tache(sequence, nouvelle.manifeste().source_mise_a_jour.is_some());
    if transition.bascule_commencee {
        apres.orienter(&avant)?;
        etat.refusee = sequence;
        etat.nettoyage = transition.creee.then_some(sequence);
    } else {
        if let Err(erreur) = avant.orienter(&apres) {
            service
                .basculer(
                    &candidate.configuration,
                    &pare_feu.regles,
                    &futur.regles,
                    &reservation,
                    true,
                )
                .map_err(|e| {
                    annuler_pilote(format!(
                        "{erreur} Rétablissement du service impossible : {e}"
                    ))
                })?;
            return Err(annuler_pilote(format!(
                "{erreur} Version précédente redémarrée."
            )));
        }
        etat.nettoyage = etat.version_creee.then_some(etat.sequence);
        etat.sequence = sequence;
        etat.version_creee = transition.creee;
        if rotation.is_some() {
            etat.certificat_alpha = accord.map(str::to_ascii_lowercase);
            etat.retrait_pilote = true;
        }
    }
    etat.transition = None;
    etat.garder(&inventaire)?;
    if transition.bascule_commencee {
        Ok("Bascule interrompue. Version précédente rétablie.")
    } else {
        if let Some(r) = rotation {
            r.terminer(&versions, &mut etat)?;
        }
        Ok("Version activée.")
    }
}

#[cfg(test)]
mod essai;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn le_service_cible_attend_le_recu_avant_de_rendre_la_main() -> Result<(), String> {
        let programmes = std::env::temp_dir().join(format!("accio-relais-{}", std::process::id()));
        let lieux = dossiers::Emplacements {
            programmes,
            donnees: Default::default(),
            nom_service: "Essai",
            essai: true,
        };
        let versions = lieux.programmes.join("Versions");
        let lire = |etat: &Etat, sequence: u64| -> Result<Offre, String> {
            let mut offre = Offre {
                obligatoire: false,
                erreur: false,
                ..Offre::indisponible()
            };
            let verrouille = existe(&super::super::chemin_verrou(&lieux.programmes))?;
            appliquer_transition(
                &mut offre,
                etat,
                &versions.join(sequence.to_string()),
                &versions,
                verrouille,
            );
            Ok(offre)
        };
        let mut etat = Etat::nouveau(7, 0, false, false, false);
        etat.composants = ["service", "pare-feu"]
            .map(|nom| crate::installation::Recu {
                composant: nom.into(),
                termine: true,
            })
            .into();
        let verrou = verrou(&lieux)?;
        // Un verrou seul (recherche, préparation) ne signale jamais une installation.
        assert!(!lire(&etat, 7)?.installation);
        etat.transition = Some(Transition {
            sequence: 8,
            creee: true,
            bascule_commencee: true,
        });
        assert!(!lire(&etat, 7)?.installation);
        let cible = lire(&etat, 8)?;
        assert!(cible.installation && !cible.erreur);
        assert_eq!(cible.sequence_compte, None);
        drop(verrou);
        let abandon = lire(&etat, 8)?;
        assert!(!abandon.installation && abandon.erreur);
        assert_eq!(abandon.sequence_compte, None);
        etat.transition = None;
        etat.sequence = 8;
        let fin = lire(&etat, 8)?;
        assert!(!fin.installation && !fin.erreur);
        assert_eq!(fin.sequence_compte, Some(8));
        Ok(())
    }

    #[test]
    fn offre_du_socle_exige_un_recu_hybride_et_un_seuil_authentique() -> Result<(), String> {
        use crate::mises_a_jour::{
            lire_manifeste_depuis,
            tests::{cle, paquet_test},
        };
        use std::fs;
        let versions = std::env::temp_dir().join(format!("accio-offre-{}", std::process::id()));
        fs::create_dir(&versions).map_err(|e| e.to_string())?;
        let cache = versions.join("Telechargements");
        let service = versions.join("2");
        let cle = cle();
        let windows = 26100;
        let lire_apres = |refusee| offre_dans(&service, &versions, windows, cle.cles(), refusee);
        let lire = || lire_apres(0);
        let signer = |dossier: &Path, m: &Manifeste| -> Result<(), String> {
            let json = serde_json::to_vec(m).map_err(|e| e.to_string())?;
            fs::write(dossier.join("manifeste.sig"), cle.sign(&json)).map_err(|e| e.to_string())?;
            fs::write(dossier.join("manifeste.json"), json).map_err(|e| e.to_string())
        };
        let mut m = paquet_test(&service, b"socle");
        m.moteur_natif = true;
        let hote = m
            .fichiers
            .iter_mut()
            .find(|f| f.chemin.starts_with("engine/"))
            .ok_or("Hôte absent.")?;
        hote.chemin = "engine/punktfunk-host.exe".into();
        let mut worker = hote.clone();
        worker.chemin = "engine/punktfunk-capture-worker.exe".into();
        m.fichiers.push(worker);
        signer(&service, &m)?;
        assert_eq!(lire()?.nouvelle, None);
        fs::create_dir(&cache).map_err(|e| e.to_string())?;
        let fichier = cache.join("dernier-manifeste");
        let installer_recu = |m: &Manifeste| -> Result<Vec<u8>, String> {
            signer(&cache, m)?;
            let paquet = lire_manifeste_depuis(
                &cache,
                cle.cles(),
                Origine::Paquet,
                0,
                Version::default(),
                windows,
            )?;
            let recu = paquet.recu();
            fs::write(&fichier, &recu).map_err(|e| e.to_string())?;
            Ok(recu)
        };
        installer_recu(&m)?;
        assert_eq!(lire()?.nouvelle, None);
        m.sequence += 1;
        m.version = Version(0, 3, 0);
        let mut autre = m.clone();
        autre.source_mise_a_jour = Some("https://example.invalid/autre".into());
        autre.version_minimale = Some(autre.version);
        installer_recu(&autre)?;
        assert!(lire().is_err());
        for (minimum, obligatoire) in [
            (None, false),
            (Some(Version(0, 2, 0)), false),
            (Some(Version(0, 2, 1)), true),
        ] {
            m.version_minimale = minimum;
            installer_recu(&m)?;
            let cible = cache.join(m.sequence.to_string());
            let verrou = cache.join("preparation.lock");
            use std::os::windows::fs::OpenOptionsExt;
            let envoi = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .share_mode(0)
                .custom_flags(windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE.0)
                .open(&verrou)
                .map_err(|e| e.to_string())?;
            let en_cours = lire()?;
            assert_eq!(en_cours.obligatoire, obligatoire);
            assert!(en_cours.preparation && !en_cours.erreur && en_cours.nouvelle.is_none());
            drop(envoi);
            let interrompue = lire()?;
            assert_eq!(interrompue.obligatoire, obligatoire);
            assert!(
                interrompue.erreur && !interrompue.preparation && interrompue.nouvelle.is_none()
            );
            fs::create_dir(&cible).map_err(|e| e.to_string())?;
            let offre = lire()?;
            assert!(!offre.erreur && !offre.preparation);
            for refusee in [m.sequence, m.sequence + 1] {
                let bloquee = lire_apres(refusee)?;
                assert_eq!(bloquee.obligatoire, obligatoire);
                assert!(bloquee.erreur && !bloquee.preparation && bloquee.nouvelle.is_none());
            }
            assert_eq!(lire_apres(m.sequence - 1)?, offre);
            fs::remove_dir(cible).map_err(|e| e.to_string())?;
            assert_eq!(offre.version, "0.2.0");
            assert_eq!(offre.nouvelle.as_deref(), Some("0.3.0"));
            assert_eq!(offre.obligatoire, obligatoire);
        }
        let authentique = serde_json::to_vec(&m).map_err(|e| e.to_string())?;
        let mut recu = installer_recu(&m)?;
        recu.truncate(recu.len() - authentique.len());
        m.version_minimale = None;
        recu.extend(serde_json::to_vec(&m).map_err(|e| e.to_string())?);
        fs::write(&fichier, recu).map_err(|e| e.to_string())?;
        assert!(lire().is_err());
        let ancien = [cle.signer_ancien(&authentique), authentique].concat();
        fs::write(&fichier, ancien).map_err(|e| e.to_string())?;
        assert_eq!(lire()?.nouvelle, None);
        m.version = Version(0, 1, 0);
        installer_recu(&m)?;
        assert!(lire().is_err());
        fs::remove_dir_all(versions).map_err(|e| e.to_string())
    }

    #[test]
    fn offre_locale_complete_facultative_et_sans_bascule() -> Result<(), String> {
        use crate::mises_a_jour::tests::{cle, paquet_test};
        use std::fs;
        let versions = std::env::temp_dir().join(format!("accio-local-{}", std::process::id()));
        let service = versions.join("2");
        let source = versions.join("source");
        let cache = versions.join("Telechargements");
        let cle = cle();
        let signer = |dossier: &Path, m: &Manifeste| {
            let json = serde_json::to_vec(m).unwrap();
            fs::write(dossier.join("manifeste.sig"), cle.sign(&json)).unwrap();
            fs::write(dossier.join("manifeste.json"), json).unwrap();
        };
        let creer = |dossier: &Path, contenu: &[u8]| {
            let mut m = paquet_test(dossier, contenu);
            m.moteur_natif = true;
            m.source_mise_a_jour = Some("https://example.invalid/alpha".into());
            let hote = m
                .fichiers
                .iter_mut()
                .find(|f| f.chemin.starts_with("engine/"))
                .unwrap();
            fs::rename(
                dossier.join(&hote.chemin),
                dossier.join("engine/punktfunk-host.exe"),
            )
            .unwrap();
            hote.chemin = "engine/punktfunk-host.exe".into();
            let mut worker = hote.clone();
            worker.chemin = "engine/punktfunk-capture-worker.exe".into();
            fs::copy(dossier.join(&hote.chemin), dossier.join(&worker.chemin)).unwrap();
            m.fichiers.push(worker);
            m
        };
        let actif = creer(&service, b"service");
        signer(&service, &actif);
        let mut futur = creer(&source, b"nouveau");
        futur.sequence += 1;
        futur.version = Version(0, 3, 0);
        fs::create_dir(&cache).unwrap();
        let proposer = |refusee| proposer_dans(&source, &actif, refusee, &cache, 26100, cle.cles());
        let lire = || offre_dans(&service, &versions, 26100, cle.cles(), 0);
        let mut autre = futur.clone();
        autre.version_minimale = Some(futur.version);
        signer(&source, &autre);
        assert!(proposer(0).is_err());
        autre = futur.clone();
        autre.source_mise_a_jour = Some("https://example.invalid/beta".into());
        signer(&source, &autre);
        assert!(proposer(0).is_err());
        signer(&source, &futur);
        assert!(proposer(futur.sequence).is_err());
        fs::write(source.join("accio-pc.exe"), b"falsifie").unwrap();
        assert!(proposer(0).is_err());
        assert!(!cache.join("dernier-manifeste").exists());
        fs::write(source.join("accio-pc.exe"), b"nouveau").unwrap();
        proposer(0)?;
        proposer(0)?;
        let offre = lire()?;
        assert_eq!(offre.nouvelle.as_deref(), Some("0.3.0"));
        assert!(!offre.obligatoire && !offre.erreur && !offre.preparation);
        assert_eq!(fs::read(service.join("accio-pc.exe")).unwrap(), b"service");
        assert!(!versions.join("3").exists());
        futur.sequence += 1;
        signer(&source, &futur);
        assert!(proposer(0).is_err());
        assert_eq!(lire()?, offre);
        fs::remove_dir_all(versions).map_err(|e| e.to_string())
    }

    #[test]
    fn bascule_a_chaud_requiert_les_memes_pilotes_et_la_coordination() {
        let racine =
            std::env::temp_dir().join(format!("accio-pilotes-bascule-{}", std::process::id()));
        std::fs::create_dir(&racine).unwrap();
        let mut a = crate::mises_a_jour::tests::paquet_test(&racine, b"socle");
        std::fs::remove_dir_all(racine).unwrap();
        assert!(!pilotes_compatibles(&a, &a));
        a.moteur_natif = true;
        assert!(pilotes_compatibles(&a, &a));
        let mut autre = a.clone();
        autre.moteur_natif = false;
        assert!(!pilotes_compatibles(&a, &autre));
        a.moteur_natif = false;
        a.coordination_diffusion = true;
        let mut b = a.clone();
        b.fichiers[0].sha256 = "11".repeat(32);
        assert!(pilotes_compatibles(&a, &b));
        b.fichiers.last_mut().unwrap().sha256 = "22".repeat(32);
        assert!(!pilotes_compatibles(&a, &b));
    }
}
