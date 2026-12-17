//! Aperçu de l'interface avec le faux moteur de la simulation.
//!
//! accio-pc-apercu                          fenêtre principale, premier lancement
//! accio-pc-apercu --scenario p02-session   fenêtre principale ou installateur dans un état donné
//! accio-pc-apercu --installateur           installation simulée de bout en bout
//! accio-pc-apercu --images <dossier> [--echelles 1,1.5,2] [--filtre p0]
//! accio-pc-apercu --icones <dossier>       icônes de la zone de notification (.ico)

use std::path::{Path, PathBuf};
use std::rc::Rc;

use accio_pc_interface::contrat::{Apparence, EcranInstallation, ModeInstallation};
use accio_pc_interface::liaison::{Interface, InterfaceInstallation};
use accio_pc_interface::rendu::Rendu;
use accio_pc_interface::simulation::{self, Fenetre, Scenario};
use accio_pc_interface::{horloge, systeme};
use slint::ComponentHandle;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let valeur = |nom: &str| {
        args.iter()
            .position(|a| a == nom)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let r = if let Some(dossier) = valeur("--images") {
        let echelles = valeur("--echelles").unwrap_or_else(|| "1".into());
        images(
            Path::new(&dossier),
            &echelles
                .split(',')
                .filter_map(|e| e.trim().parse::<f32>().ok())
                .collect::<Vec<_>>(),
            valeur("--filtre").as_deref(),
        )
    } else if let Some(dossier) = valeur("--icones") {
        icones(Path::new(&dossier))
    } else if args.iter().any(|a| a == "--installateur") {
        interactif_installateur(simulation::installation(
            ModeInstallation::Installation,
            EcranInstallation::Bienvenue,
        ))
    } else if let Some(nom) = valeur("--scenario") {
        match simulation::scenarios().into_iter().find(|s| s.nom == nom) {
            Some(Scenario {
                fenetre: Fenetre::Installateur(e),
                ..
            }) => interactif_installateur(e),
            Some(Scenario {
                fenetre: Fenetre::Principale(p),
                ..
            }) => interactif(p.etat, p.page),
            None => Err(format!("scénario inconnu : {nom}")),
        }
    } else {
        let mut e = simulation::etat_base();
        e.appareils.clear();
        e.acces = accio_pc_interface::contrat::Acces::Desactive;
        interactif(e, accio_pc_interface::Page::Association)
    };
    if let Err(e) = r {
        eprintln!("Erreur : {e}");
        std::process::exit(1);
    }
}

fn interactif(
    etat: accio_pc_interface::contrat::EtatApp,
    page: accio_pc_interface::Page,
) -> Result<(), String> {
    let sim = simulation::SimulationApp::nouvelle(etat);
    let interface = Rc::new(
        Interface::nouvelle(Rc::new(simulation::MoteurSimule(sim.clone())))
            .map_err(|e| e.to_string())?,
    );
    *sim.interface.borrow_mut() = Rc::downgrade(&interface);
    interface
        .fenetre
        .set_texte_licences(simulation::LICENCES_EXEMPLE.into());
    interface.appliquer(&sim.etat.borrow());
    systeme::placer(interface.fenetre.window(), false);
    interface.fenetre.show().map_err(|e| e.to_string())?;
    let _t = {
        let sim = sim.clone();
        systeme::suivre_principale(&interface.fenetre, move || {
            sim.etat.borrow().reglages.apparence
        })
    };
    if page == accio_pc_interface::Page::Association {
        interface.ouvrir_page(accio_pc_interface::contrat::Page::Association);
    } else {
        interface.fenetre.set_page(page);
    }
    slint::run_event_loop().map_err(|e| e.to_string())
}

fn interactif_installateur(
    etat: accio_pc_interface::contrat::EtatInstallation,
) -> Result<(), String> {
    let sim = simulation::SimulationInstallation::nouvelle(etat);
    let interface = Rc::new(
        InterfaceInstallation::nouvelle(Rc::new(simulation::MoteurInstallationSimule(sim.clone())))
            .map_err(|e| e.to_string())?,
    );
    *sim.interface.borrow_mut() = Rc::downgrade(&interface);
    interface
        .fenetre
        .set_texte_licences(simulation::LICENCES_EXEMPLE.into());
    interface.appliquer(&sim.etat.borrow());
    systeme::placer(interface.fenetre.window(), true);
    interface.fenetre.show().map_err(|e| e.to_string())?;
    let _t = systeme::suivre_installateur(&interface.fenetre, || Apparence::Systeme);
    slint::run_event_loop().map_err(|e| e.to_string())
}

fn images(dossier: &Path, echelles: &[f32], filtre: Option<&str>) -> Result<(), String> {
    let rendu = Rendu::installer()?;
    horloge::figer(Some(simulation::MAINTENANT));
    let mut n = 0;
    for s in simulation::scenarios() {
        if filtre.is_some_and(|f| !s.nom.starts_with(f)) {
            continue;
        }
        let apparence = if s.clair {
            Apparence::Clair
        } else {
            Apparence::Sombre
        };
        for &echelle in echelles {
            let suffixe = if echelles.len() > 1 {
                format!("@{echelle}x")
            } else {
                String::new()
            };
            let fichier: PathBuf = dossier.join(format!("{}{suffixe}.png", s.nom));
            match &s.fenetre {
                Fenetre::Installateur(e) => {
                    let i = InterfaceInstallation::nouvelle(Rc::new(Rien))
                        .map_err(|e| e.to_string())?;
                    i.fenetre
                        .global::<accio_pc_interface::Mouvement>()
                        .set_vivant(false);
                    systeme::appliquer_apparence(
                        &i.fenetre.global::<accio_pc_interface::Palette>(),
                        apparence,
                    );
                    i.fenetre.set_barre_simulee(true);
                    i.fenetre
                        .set_texte_licences(simulation::LICENCES_EXEMPLE.into());
                    i.appliquer(e);
                    i.fenetre.show().map_err(|e| e.to_string())?;
                    rendu.photographier(s.largeur, s.hauteur + 40.0, echelle, &fichier)?;
                    i.fenetre.hide().ok();
                }
                Fenetre::Principale(p) => {
                    let i = Interface::nouvelle(Rc::new(Rien)).map_err(|e| e.to_string())?;
                    i.fenetre
                        .global::<accio_pc_interface::Mouvement>()
                        .set_vivant(false);
                    i.fenetre.set_barre_simulee(true);
                    i.fenetre
                        .set_texte_licences(simulation::LICENCES_EXEMPLE.into());
                    let mut etat = p.etat.clone();
                    etat.reglages.apparence = apparence;
                    i.appliquer(&etat);
                    i.fenetre.set_page(p.page);
                    i.fenetre.set_cible(p.cible);
                    i.fenetre.set_saisie(p.saisie.clone().into());
                    if p.confirmation == accio_pc_interface::Confirmation::Rapport {
                        let r = i.fenetre.global::<accio_pc_interface::Rapports>();
                        r.set_disponible(true);
                        r.set_destinataire("exemple.invalid".into());
                        r.set_retour(
                            "Destinataire : exemple.invalid. Aucune capture jointe.".into(),
                        );
                        r.set_ouvert(true);
                    } else {
                        i.fenetre.set_confirmation(p.confirmation);
                    }
                    if let Some(b) = &p.bref {
                        i.bref(b);
                    }
                    i.fenetre.show().map_err(|e| e.to_string())?;
                    rendu.photographier(s.largeur, s.hauteur + 40.0, echelle, &fichier)?;
                    i.fenetre.hide().ok();
                }
            }
            n += 1;
        }
    }
    println!("{n} images dans {}", dossier.display());
    Ok(())
}

struct Rien;
impl accio_pc_interface::contrat::Moteur for Rien {
    fn commande(&self, _: accio_pc_interface::contrat::Commande) {}
}
impl accio_pc_interface::contrat::MoteurInstallation for Rien {
    fn action(&self, _: accio_pc_interface::contrat::ActionInstallation) {}
}

fn icones(dossier: &Path) -> Result<(), String> {
    use accio_pc_interface::EtatIcone;
    let rendu = Rendu::installer()?;
    std::fs::create_dir_all(dossier).map_err(|e| e.to_string())?;
    let tailles = [16u32, 20, 24, 32, 40, 48, 64];
    for (etat, nom) in [
        (EtatIcone::Pret, "pret"),
        (EtatIcone::Session, "session"),
        (EtatIcone::Pause, "pause"),
        (EtatIcone::Probleme, "probleme"),
    ] {
        for claire in [false, true] {
            let mut images = Vec::new();
            for &t in &tailles {
                let c = accio_pc_interface::IconeNotification::new().map_err(|e| e.to_string())?;
                c.set_etat(etat);
                c.set_barre_claire(claire);
                c.show().map_err(|e| e.to_string())?;
                let tmp = std::env::temp_dir().join(format!("accio-icone-{t}.png"));
                rendu.photographier(t as f32, t as f32, 1.0, &tmp)?;
                images.push((t, std::fs::read(&tmp).map_err(|e| e.to_string())?));
                std::fs::remove_file(&tmp).ok();
                c.hide().ok();
            }
            let fichier = dossier.join(format!("{nom}{}.ico", if claire { "-clair" } else { "" }));
            std::fs::write(&fichier, ico(&images)).map_err(|e| e.to_string())?;
        }
    }
    println!("8 icônes dans {}", dossier.display());
    Ok(())
}

/// Fichier .ico fait d'images PNG (Windows Vista et suivants)
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(&[0, 0, 1, 0]);
    o.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut decalage = 6 + 16 * images.len() as u32;
    for (t, png) in images {
        let d = if *t >= 256 { 0 } else { *t as u8 };
        o.extend_from_slice(&[d, d, 0, 0, 1, 0, 32, 0]);
        o.extend_from_slice(&(png.len() as u32).to_le_bytes());
        o.extend_from_slice(&decalage.to_le_bytes());
        decalage += png.len() as u32;
    }
    for (_, png) in images {
        o.extend_from_slice(png);
    }
    o
}
