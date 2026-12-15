//! Renouvellement sur le même périphérique, sous le verrou du socle et hors diffusion.
//! La version précédente et sa confiance restent disponibles jusqu’au reçu de bascule.
use super::{Etat, PiloteEcran, dossiers, espace_donnees};
use crate::installation::Composant;
use crate::installation_windows::{
    certificat_alpha::{CHEMIN, Certificat, verifier_consentement},
    maintenance::{Reservation, reserver_natif},
};
use crate::mises_a_jour::{Manifeste, lire_borne};
use std::path::Path;

fn hash<'a>(m: &'a Manifeste, nom: &str) -> Result<&'a str, String> {
    m.fichiers
        .iter()
        .find(|f| f.chemin == nom)
        .map(|f| f.sha256.as_str())
        .ok_or_else(|| format!("Fichier du pilote absent : {nom}."))
}

pub(super) fn autoriser(
    ancien: &Manifeste,
    nouveau: &Manifeste,
    etat: &Etat,
    accord: Option<&str>,
) -> Result<(), String> {
    let a = etat
        .certificat_alpha
        .as_deref()
        .ok_or("Aucun accord initial pour l’écran.")?;
    let b = accord.ok_or("Utilisez l’installateur pour renouveler le pilote d’écran.")?;
    verifier_consentement(ancien, a)?;
    verifier_consentement(nouveau, b)?;
    let (Some(e1), Some(e2)) = (&ancien.editeurs, &nouveau.editeurs) else {
        return Err("Éditeurs du pilote absents.".into());
    };
    let autres = |m: &Manifeste| {
        m.fichiers
            .iter()
            .filter(|f| {
                f.chemin.to_ascii_lowercase().starts_with("pilotes/")
                    && !matches!(
                        f.chemin.as_str(),
                        CHEMIN
                            | "pilotes/ecran/AccioVDD.dll"
                            | "pilotes/ecran/AccioVDD.cat"
                            | "pilotes/ecran/AccioVDD.inf"
                    )
            })
            .map(|f| (f.chemin.clone(), f.sha256.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    if !ancien.moteur_natif
        || !nouveau.moteur_natif
        || ancien.profil_nvidia != nouveau.profil_nvidia
        || ancien.source_mise_a_jour.is_some() != nouveau.source_mise_a_jour.is_some()
        || !etat.version_creee
        || e1.manette != e2.manette
        || e2.ecran.len() != 1
        || autres(ancien) != autres(nouveau)
        || [
            "pilote-écran",
            "certificat-alpha-racine",
            "certificat-alpha-éditeur",
        ]
        .iter()
        .any(|nom| {
            !etat
                .composants
                .iter()
                .any(|r| r.termine && r.composant == *nom)
        })
    {
        return Err("Les composants existants ne permettent pas ce renouvellement.".into());
    }
    for nom in [
        CHEMIN,
        "pilotes/ecran/AccioVDD.inf",
        "pilotes/ecran/AccioVDD.cat",
        "pilotes/ecran/AccioVDD.dll",
    ] {
        if hash(ancien, nom)?.eq_ignore_ascii_case(hash(nouveau, nom)?) {
            return Err(format!(
                "Le renouvellement doit inclure une nouvelle version de {nom}."
            ));
        }
    }
    Ok(())
}

struct VersionEcran {
    pilote: PiloteEcran,
    certificat: Vec<u8>,
}

impl VersionEcran {
    fn ouvrir(versions: &Path, m: &Manifeste) -> Result<Self, String> {
        let version = versions.join(m.sequence.to_string());
        let empreinte = hash(m, CHEMIN)?;
        verifier_consentement(m, empreinte)?;
        Ok(Self {
            pilote: PiloteEcran {
                reprendre_essai: false,
                inf: version.join("pilotes/ecran/AccioVDD.inf"),
                catalogue: version.join("pilotes/ecran/AccioVDD.cat"),
                verificateur: version.join("accio-pc.exe"),
                editeurs: vec![empreinte.to_owned()],
                recu: versions.join("recu-ecran.json"),
            },
            certificat: lire_borne(&version.join(CHEMIN), 16384)?,
        })
    }

    fn confiance(&self, racine: bool) -> Certificat<'_> {
        Certificat {
            der: &self.certificat,
            racine,
        }
    }

    fn retirer(&self) -> Result<(), String> {
        self.pilote.retirer_inutilise()?;
        self.confiance(false).retirer(false)?;
        self.confiance(true).retirer(false)
    }
}

pub(super) struct Rotation<'a> {
    avant: VersionEcran,
    apres: VersionEcran,
    _reservation: &'a Reservation,
}

impl<'a> Rotation<'a> {
    pub(super) fn ouvrir(
        versions: &Path,
        ancien: &Manifeste,
        nouveau: &Manifeste,
        reservation: &'a Reservation,
        reprise: bool,
    ) -> Result<Self, String> {
        let avant = VersionEcran::ouvrir(versions, ancien)?;
        let apres = VersionEcran::ouvrir(versions, nouveau)?;
        if !reprise {
            avant.pilote.verifier_propriete()?;
            if apres.pilote.publie_verifie()?.is_some() {
                return Err("Le pilote proposé existe déjà sur ce PC.".into());
            }
            for racine in [true, false] {
                if !avant.confiance(racine).present()? || apres.confiance(racine).present()? {
                    return Err(
                        "La confiance du pilote a été modifiée en dehors du compagnon.".into(),
                    );
                }
            }
        }
        Ok(Self {
            avant,
            apres,
            _reservation: reservation,
        })
    }

    pub(super) fn appliquer(&self) -> Result<(), String> {
        self.apres.confiance(true).installer()?;
        self.apres.confiance(false).installer()?;
        self.apres.pilote.preparer_renouvellement()?;
        self.apres.pilote.selectionner(&self.avant.pilote)
    }

    pub(super) fn annuler(&self) -> Result<(), String> {
        self.avant.pilote.selectionner(&self.apres.pilote)?;
        self.apres.retirer()
    }

    pub(super) fn terminer(&self, versions: &Path, etat: &mut Etat) -> Result<(), String> {
        self.apres.pilote.verifier_propriete()?;
        self.avant.retirer()?;
        etat.retrait_pilote = false;
        etat.garder(&versions.join("installation.json"))
    }
}

pub(super) fn reprendre_retrait(
    lieux: &dossiers::Emplacements,
    etat: &mut Etat,
) -> Result<(), String> {
    if !etat.retrait_pilote {
        return Ok(());
    }
    let n = etat
        .nettoyage
        .filter(|&n| n != 0 && n != etat.sequence)
        .ok_or("Reçu de retrait du pilote incomplet.")?;
    let versions = lieux.programmes.join("Versions");
    let windows = crate::materiel::version_windows()?.build;
    let ouvrir =
        |seq| super::actualisation::version(&versions, seq, windows, crate::mises_a_jour::CLES);
    let ancien = ouvrir(n)?;
    let nouveau = ouvrir(etat.sequence)?;
    let moteur = espace_donnees(lieux, etat, false)?.join("Moteur");
    let reservation =
        reserver_natif(&moteur)?.ok_or("Diffusion en cours. Retrait du pilote différé.")?;
    Rotation::ouvrir(
        &versions,
        ancien.manifeste(),
        nouveau.manifeste(),
        &reservation,
        true,
    )?
    .terminer(&versions, etat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        installation::Recu,
        mises_a_jour::{Fichier, tests::paquet_test},
    };

    #[test]
    fn seuls_les_quatre_fichiers_du_pilote_peuvent_etre_renouveles_avec_accord() {
        let racine =
            std::env::temp_dir().join(format!("accio-renouvellement-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier neuf");
        let mut a = paquet_test(&racine, b"avant");
        std::fs::remove_dir_all(&racine).expect("nettoyage");
        a.moteur_natif = true;
        let ancien = "ab".repeat(32);
        let accord = "55".repeat(32);
        a.fichiers.push(Fichier {
            chemin: CHEMIN.into(),
            taille: 128,
            sha256: ancien.clone(),
        });
        let mut b = a.clone();
        b.editeurs.as_mut().expect("éditeurs").ecran = vec![accord.clone()];
        for f in &mut b.fichiers {
            if f.chemin.starts_with("pilotes/ecran/") {
                f.sha256 = accord.clone();
            }
        }
        let mut etat = Etat::nouveau(1, 48989, true, true, true);
        etat.version_creee = true;
        etat.certificat_alpha = Some(ancien.clone());
        for nom in [
            "pilote-écran",
            "certificat-alpha-racine",
            "certificat-alpha-éditeur",
        ] {
            etat.composants.push(Recu {
                composant: nom.into(),
                termine: true,
            });
        }
        assert!(autoriser(&a, &b, &etat, Some(&accord)).is_ok());
        assert!(autoriser(&a, &b, &etat, None).is_err());
        assert!(autoriser(&a, &b, &etat, Some(&ancien)).is_err());
        for i in 3..a.fichiers.len() {
            let mut c = b.clone();
            c.fichiers[i].sha256 = if c.fichiers[i].chemin.starts_with("pilotes/ecran/") {
                a.fichiers[i].sha256.clone()
            } else {
                "77".repeat(32)
            };
            assert!(
                autoriser(&a, &c, &etat, Some(&accord)).is_err(),
                "{}",
                c.fichiers[i].chemin
            );
        }
        let mut c = b.clone();
        c.editeurs.as_mut().expect("éditeurs").manette.clear();
        assert!(autoriser(&a, &c, &etat, Some(&accord)).is_err());
        etat.composants[0].termine = false;
        assert!(autoriser(&a, &b, &etat, Some(&accord)).is_err());
    }
}
