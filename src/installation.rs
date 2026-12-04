//! Transactions d'installation. Les adaptateurs Windows possèdent les opérations système.

use serde::{Deserialize, Serialize};

pub trait Composant {
    fn nom(&self) -> &'static str;
    fn present(&self) -> Result<bool, String>;
    /// En cas d'échec partiel, `retirer` doit aussi pouvoir annuler cette étape.
    fn installer(&mut self) -> Result<(), String>;
    fn retirer(&mut self, supprimer_donnees: bool) -> Result<(), String>;
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recu {
    pub composant: String,
    pub termine: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Progression {
    pub etape: String,
    pub pourcentage: u8,
    pub etat: &'static str,
    pub erreur: Option<String>,
}

fn verifier_plan(composants: &[&mut dyn Composant], recus: &[Recu]) -> Result<(), String> {
    let mut noms = std::collections::BTreeSet::new();
    for c in composants.iter() {
        if !noms.insert(c.nom()) {
            return Err("Composant répété dans le plan d'installation.".into());
        }
    }
    let mut connus = std::collections::BTreeSet::new();
    for r in recus.iter() {
        if !noms.contains(r.composant.as_str()) || !connus.insert(r.composant.as_str()) {
            return Err("Inventaire d'installation incompatible ou répété.".into());
        }
    }
    Ok(())
}

/// `garder` écrit l'état protégé avant chaque mutation. Un reçu inachevé permet la reprise.
pub fn installer(
    composants: &mut [&mut dyn Composant],
    recus: &mut Vec<Recu>,
    garder: &mut dyn FnMut(&[Recu]) -> Result<(), String>,
    suivre: &mut dyn FnMut(Progression),
) -> Result<(), String> {
    verifier_plan(composants, recus)?;
    if recus.iter().any(|r| !r.termine) {
        return Err(
            "Installation interrompue : retirer les composants enregistrés avant de reprendre."
                .into(),
        );
    }
    // Tous les contrôles précèdent la première mutation.
    let presents = composants
        .iter()
        .map(|c| c.present())
        .collect::<Result<Vec<_>, _>>()?;
    let avant = recus.clone();
    let mut faits = Vec::new();
    let total = composants.len().max(1);
    for i in 0..composants.len() {
        let nom = composants[i].nom();
        let pourcentage = ((i + 1) * 100 / total) as u8;
        if presents[i] {
            suivre(Progression {
                etape: nom.into(),
                pourcentage,
                etat: "présent",
                erreur: None,
            });
            continue;
        }
        recus.retain(|r| r.composant != nom);
        recus.push(Recu {
            composant: nom.into(),
            termine: false,
        });
        let resultat = garder(recus)
            .and_then(|()| {
                faits.push(i);
                composants[i].installer()
            })
            .and_then(|()| {
                if let Some(r) = recus.iter_mut().find(|r| r.composant == nom) {
                    r.termine = true;
                }
                garder(recus)
            });
        if let Err(erreur) = resultat {
            suivre(Progression {
                etape: nom.into(),
                pourcentage,
                etat: "erreur",
                erreur: Some(erreur.clone()),
            });
            // Si le retrait échoue, garder les dépendances : elles peuvent encore être utilisées.
            for &j in faits.iter().rev() {
                let c = &mut composants[j];
                if let Err(retrait) = c.retirer(true) {
                    return Err(format!(
                        "{} : {erreur} ; annulation de {} impossible : {retrait}",
                        nom,
                        c.nom()
                    ));
                }
                recus.retain(|r| r.composant != c.nom());
                if let Some(r) = avant.iter().find(|r| r.composant == c.nom()) {
                    recus.push(r.clone());
                }
                garder(recus)
                    .map_err(|e| format!("{erreur} ; état de l'annulation non enregistré : {e}"))?;
                suivre(Progression {
                    etape: c.nom().into(),
                    pourcentage,
                    etat: "retiré",
                    erreur: None,
                });
            }
            *recus = avant;
            garder(recus).map_err(|e| format!("{erreur} ; inventaire non rétabli : {e}"))?;
            return Err(format!("{nom} : {erreur}"));
        }
        suivre(Progression {
            etape: nom.into(),
            pourcentage,
            etat: "installé",
            erreur: None,
        });
    }
    Ok(())
}

/// Ne retire que les composants enregistrés par cette installation, en ordre inverse.
pub fn retirer(
    composants: &mut [&mut dyn Composant],
    recus: &mut Vec<Recu>,
    supprimer_donnees: bool,
    garder: &mut dyn FnMut(&[Recu]) -> Result<(), String>,
    suivre: &mut dyn FnMut(Progression),
) -> Result<(), String> {
    verifier_plan(composants, recus)?;
    let total = recus.len().max(1);
    let mut nombre = 0;
    for c in composants.iter_mut().rev() {
        if !recus.iter().any(|r| r.composant == c.nom()) {
            continue;
        }
        c.retirer(supprimer_donnees)
            .map_err(|e| format!("Retrait de {} : {e}", c.nom()))?;
        recus.retain(|x| x.composant != c.nom());
        garder(recus)?;
        nombre += 1;
        suivre(Progression {
            etape: c.nom().into(),
            pourcentage: (nombre * 100 / total) as u8,
            etat: "retiré",
            erreur: None,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Faux {
        nom: &'static str,
        present: bool,
        echoue: bool,
        retrait_echoue: bool,
        trace: Rc<RefCell<Vec<String>>>,
    }
    impl Composant for Faux {
        fn nom(&self) -> &'static str {
            self.nom
        }
        fn present(&self) -> Result<bool, String> {
            Ok(self.present)
        }
        fn installer(&mut self) -> Result<(), String> {
            self.trace.borrow_mut().push(format!("+{}", self.nom));
            self.present = true;
            if self.echoue {
                Err("panne simulée".into())
            } else {
                Ok(())
            }
        }
        fn retirer(&mut self, _: bool) -> Result<(), String> {
            self.trace.borrow_mut().push(format!("-{}", self.nom));
            if self.retrait_echoue {
                return Err("retrait refusé".into());
            }
            self.present = false;
            Ok(())
        }
    }
    fn faux(nom: &'static str, trace: &Rc<RefCell<Vec<String>>>) -> Faux {
        Faux {
            nom,
            present: false,
            echoue: false,
            retrait_echoue: false,
            trace: Rc::clone(trace),
        }
    }

    #[test]
    fn echec_partiel_annule_en_ordre_inverse_sans_toucher_au_preexistant() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut a = faux("existant", &trace);
        a.present = true;
        let mut b = faux("dossiers", &trace);
        let mut c = faux("service", &trace);
        c.echoue = true;
        let mut recus = Vec::new();
        assert!(
            installer(
                &mut [&mut a, &mut b, &mut c],
                &mut recus,
                &mut |_| Ok(()),
                &mut |_| {}
            )
            .is_err()
        );
        assert_eq!(
            *trace.borrow(),
            ["+dossiers", "+service", "-service", "-dossiers"]
        );
        assert!(recus.is_empty());
        assert!(a.present);
    }

    #[test]
    fn relance_idempotente_et_progression_complete() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut a = faux("service", &trace);
        let mut recus = Vec::new();
        let mut progression = Vec::new();
        for _ in 0..2 {
            installer(&mut [&mut a], &mut recus, &mut |_| Ok(()), &mut |e| {
                progression.push(e)
            })
            .expect("installation");
        }
        assert_eq!(*trace.borrow(), ["+service"]);
        assert_eq!(recus.len(), 1);
        assert_eq!(progression.len(), 2);
        assert_eq!(progression.last().expect("progression").pourcentage, 100);
    }

    #[test]
    fn inventaire_inconnu_ne_declenche_aucun_retrait() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut a = faux("service", &trace);
        let mut recus = vec![
            Recu {
                composant: "inconnu".into(),
                termine: true,
            },
            Recu {
                composant: "service".into(),
                termine: true,
            },
        ];
        assert!(
            retirer(
                &mut [&mut a],
                &mut recus,
                false,
                &mut |_| Ok(()),
                &mut |_| {}
            )
            .is_err()
        );
        assert!(trace.borrow().is_empty());
    }

    #[test]
    fn annulation_refusee_conserve_les_dependances_et_leur_inventaire() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut a = faux("dossiers", &trace);
        let mut b = faux("service", &trace);
        b.echoue = true;
        b.retrait_echoue = true;
        let mut recus = Vec::new();
        let erreur = installer(
            &mut [&mut a, &mut b],
            &mut recus,
            &mut |_| Ok(()),
            &mut |_| {},
        )
        .expect_err("échec");
        assert!(erreur.contains("panne simulée") && erreur.contains("retrait refusé"));
        assert_eq!(*trace.borrow(), ["+dossiers", "+service", "-service"]);
        assert_eq!(recus.len(), 2);
        assert!(!recus[1].termine);
    }

    #[test]
    fn inventaire_non_enregistrable_empeche_la_mutation() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut a = faux("service", &trace);
        let mut recus = Vec::new();
        assert!(
            installer(
                &mut [&mut a],
                &mut recus,
                &mut |_| Err("disque plein".into()),
                &mut |_| {}
            )
            .is_err()
        );
        assert!(trace.borrow().is_empty());
        assert!(recus.is_empty());
    }
}
