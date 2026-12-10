//! Activation d'un paquet du cache privé et reprise d'une transaction sous le verrou du socle.
use super::{
    Etat, PaquetVerifie, Transition, Version, dossiers, espace_donnees, execution, existe,
    fichiers, verrou,
};
use crate::mises_a_jour::{Manifeste, Origine};
use accio_pc_securite::publication::ClesPublication;
use std::path::Path;

fn pilotes_compatibles(actif: &Manifeste, futur: &Manifeste) -> bool {
    let pilotes = |m: &Manifeste| {
        m.fichiers
            .iter()
            .filter(|f| f.chemin.to_ascii_lowercase().starts_with("pilotes/"))
            .map(|f| (f.chemin.to_ascii_lowercase(), f.sha256.to_ascii_lowercase()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    actif.coordination_diffusion
        && futur.coordination_diffusion
        && actif.moteur_natif == futur.moteur_natif
        && actif.source_mise_a_jour.is_some() == futur.source_mise_a_jour.is_some()
        && actif.profil_nvidia == futur.profil_nvidia
        && pilotes(actif) == pilotes(futur)
        && actif.editeurs == futur.editeurs
}

fn version(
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

pub fn synchroniser(essai: bool) -> Result<&'static str, String> {
    let lieux = dossiers::Emplacements::systeme(essai)?;
    let _installation = verrou(&lieux)?;
    let versions = lieux.programmes.join("Versions");
    let inventaire = versions.join("installation.json");
    let mut etat = Etat::lire(&inventaire)?;
    let cles = crate::mises_a_jour::CLES;
    if etat.transition.is_some() {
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
    let adresse = courant
        .manifeste()
        .source_mise_a_jour
        .as_deref()
        .ok_or("Source de mise à jour absente du manifeste installé.")?;
    let cache = super::cache_telechargement(&versions)?;
    let dossier = versions.join(sequence.to_string());
    let obtenu = crate::mises_a_jour::telechargement::charger(
        adresse,
        &cache,
        (sequence.max(etat.refusee), numero),
        windows,
        Some((&courant, &dossier)),
    )?;
    if obtenu == dossier {
        return Ok("Version déjà active.");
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

fn activer_sous_verrou(
    lieux: &dossiers::Emplacements,
    cles: ClesPublication<'_>,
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
    if !pilotes_compatibles(ancienne.manifeste(), nouvelle.manifeste()) {
        return Err(
            "Cette version nécessite une installation des pilotes ou des composants du moteur."
                .into(),
        );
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
    let Some(reservation) =
        crate::installation_windows::maintenance::reserver(&espace.join("Moteur"))?
    else {
        return Ok("Diffusion en cours. Version en attente.");
    };
    if !transition.bascule_commencee {
        etat.transition = Some(Transition {
            bascule_commencee: true,
            ..transition.clone()
        });
        etat.garder(&inventaire)?;
    }
    service.basculer(
        &candidate.configuration,
        &pare_feu.regles,
        &futur.regles,
        &reservation,
        transition.bascule_commencee,
    )?;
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
                .map_err(|e| format!("{erreur} Rétablissement du service impossible : {e}"))?;
            return Err(format!("{erreur} Version précédente redémarrée."));
        }
        etat.nettoyage = etat.version_creee.then_some(etat.sequence);
        etat.sequence = sequence;
        etat.version_creee = transition.creee;
    }
    etat.transition = None;
    etat.garder(&inventaire)?;
    if transition.bascule_commencee {
        Ok("Bascule interrompue. Version précédente rétablie.")
    } else {
        Ok("Version activée.")
    }
}

#[cfg(test)]
mod essai;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bascule_a_chaud_requiert_les_memes_pilotes_et_la_coordination() {
        let racine =
            std::env::temp_dir().join(format!("accio-pilotes-bascule-{}", std::process::id()));
        std::fs::create_dir(&racine).unwrap();
        let mut a = crate::mises_a_jour::tests::paquet_test(&racine, b"socle");
        std::fs::remove_dir_all(racine).unwrap();
        assert!(!pilotes_compatibles(&a, &a));
        a.coordination_diffusion = true;
        let mut b = a.clone();
        b.fichiers[0].sha256 = "11".repeat(32);
        assert!(pilotes_compatibles(&a, &b));
        b.fichiers.last_mut().unwrap().sha256 = "22".repeat(32);
        assert!(!pilotes_compatibles(&a, &b));
    }
}
