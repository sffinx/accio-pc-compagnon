use accio_pc_interface::{
    Confirmation,
    contrat::{Apparence, Commande, EtatPc, Moteur, Page, ReglageModifie},
    liaison::Interface,
    rendu::Rendu,
    simulation::etat_base,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
struct Observateur(RefCell<Vec<Commande>>);

impl Moteur for Observateur {
    fn commande(&self, commande: Commande) {
        self.0.borrow_mut().push(commande);
    }
}

#[test]
fn reglages_reels_du_bureau() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    let actions = Rc::new(Observateur::default());
    let ui = Interface::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
    let fenetre = ui.fenetre.window();
    ui.fenetre.show().map_err(|e| e.to_string())?;
    let mut etat = etat_base();
    assert_eq!(etat.reglages.apparence, Apparence::Sombre);
    // Fenêtre étroite restaurée en session, deux appareils, compte actif.
    let mut session = etat.clone();
    session.pc = EtatPc::Session;
    session.session = Some("iPhone".into());
    session.appareils.push(etat.appareils[0].clone());
    ui.appliquer(&session);
    fenetre.set_size(PhysicalSize::new(430, 679));
    rendu.avancer(Duration::from_secs(1));
    let appui = |x, y| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerMoved { position });
        fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
        fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    let clic = |x, y| {
        appui(x, y);
        rendu.avancer(Duration::from_millis(300));
    };
    clic(215., 297.);
    assert_eq!(actions.0.take(), [Commande::TerminerSession]);
    assert!(ui.fenetre.get_fermeture());
    clic(215., 297.);
    assert!(actions.0.take().is_empty());
    ui.bref(&accio_pc_interface::contrat::Bref::FinImpossible);
    assert!(!ui.fenetre.get_fermeture());
    ui.fenetre.set_bref("".into());
    ui.fenetre.set_confirmation(Confirmation::Quitter);
    rendu.avancer(Duration::from_millis(300));
    if let Some(d) = std::env::var_os("ACCIO_APERCUS") {
        rendu.photographier(
            430.,
            679.,
            1.,
            &std::path::PathBuf::from(d).join("quitter.png"),
        )?;
    }
    assert!(actions.0.take().is_empty());
    clic(330., 386.);
    assert_eq!(ui.fenetre.get_confirmation(), Confirmation::Aucune);
    assert!(actions.0.take().is_empty());
    ui.fenetre.set_confirmation(Confirmation::Quitter);
    rendu.avancer(Duration::from_millis(300));
    clic(192., 386.);
    assert_eq!(
        actions.0.take(),
        [Commande::Quitter {
            en_session: true,
            appareil: "iPhone".into()
        }]
    );
    assert!(ui.fenetre.get_sortie_en_cours());
    clic(192., 386.);
    clic(10., 10.);
    assert_eq!(ui.fenetre.get_confirmation(), Confirmation::Quitter);
    assert!(actions.0.take().is_empty());
    ui.bref(&accio_pc_interface::contrat::Bref::FinImpossible);
    assert!(ui.fenetre.get_sortie_impossible());
    assert!(!ui.fenetre.get_sortie_en_cours());
    clic(10., 10.);
    assert_eq!(ui.fenetre.get_confirmation(), Confirmation::Aucune);
    clic(126., 570.);
    assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Acces)]);
    assert_eq!(ui.fenetre.get_page(), accio_pc_interface::Page::Acces);
    let mouvement = ui.fenetre.global::<accio_pc_interface::Mouvement>();
    mouvement.set_vivant(false);
    // La lueur traverse l’en-tête, même sur une grille fractionnaire.
    let dossier = std::env::var_os("ACCIO_APERCUS").map(std::path::PathBuf::from);
    for echelle in [2.0_f32, 1.75, 1.5, 1.25, 1.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: echelle,
        });
        let largeur = (430.0 * echelle).round() as u32;
        fenetre.set_size(PhysicalSize::new(largeur, (679.0 * echelle).round() as u32));
        rendu.avancer(Duration::from_secs(1));
        let echantillon = |nom: &str| -> Result<u8, String> {
            if let Some(d) = &dossier {
                rendu.photographier(
                    430.,
                    679.,
                    echelle,
                    &d.join(format!("retour-{nom}-{echelle}.png")),
                )?;
            }
            let image = fenetre.take_snapshot().map_err(|e| e.to_string())?;
            let largeur = largeur as usize;
            let pixel = |x: f32, y: f32| {
                image.as_slice()[(y * echelle) as usize * largeur + (x * echelle) as usize]
            };
            if nom == "normal" {
                // Le filet suit les deux bords de la carte, sans retrait lié à sa hauteur.
                for x in [24.0, 405.0] {
                    assert!(
                        pixel(x, 290.).g > pixel(16., 290.).g,
                        "Bord à {x} absent à {echelle}×"
                    );
                }
                let centre = largeur / 2;
                let moyennes = image
                    .as_slice()
                    .chunks_exact(largeur)
                    .skip((47. * echelle) as usize)
                    .take((12. * echelle) as usize)
                    .map(|ligne| {
                        ligne[centre - 20..centre + 20]
                            .iter()
                            .map(|p| u32::from(p.g))
                            .sum::<u32>() as f32
                            / 40.
                    })
                    .collect::<Vec<_>>();
                assert!(
                    moyennes.windows(2).all(|m| (m[0] - m[1]).abs() < 2.0),
                    "Coupure à {echelle}× : {moyennes:?}"
                );
                // Le sommet de la lueur passe derrière le titre. Ses courbes
                // de même intensité doivent remonter vers le centre, sans méplat.
                let vert = |x: f32, y: f32| {
                    (0..11)
                        .map(|i| u32::from(pixel(x - 5. + i as f32, y).g))
                        .sum::<u32>() as f32
                        / 11.
                };
                let seuil = vert(215., 0.) + 5.;
                let debut = |x| (1..110).find(|y| vert(x, *y as f32) >= seuil);
                let centre = debut(215.).ok_or("Lueur absente")?;
                let flanc = debut(279.).ok_or("Flanc absent")?;
                assert!(
                    centre < 50 && centre < flanc,
                    "Lueur aplatie à {echelle}× ({centre}, {flanc})"
                );
                assert!(pixel(215., 100.).g > pixel(215., 47.).g, "Lueur absente");
            }
            let p = pixel(52., 32.);
            assert!(p.g > p.b && p.b > p.r);
            Ok(p.g)
        };
        let deplacer = |x| {
            fenetre.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(x, 32.),
            });
            rendu.avancer(Duration::from_millis(150));
        };
        deplacer(92.);
        let normal = echantillon("normal")?;
        deplacer(42.);
        let survol = echantillon("survol")?;
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(42., 32.),
            button,
        });
        rendu.avancer(Duration::from_millis(150));
        let presse = echantillon("appui")?;
        deplacer(92.);
        fenetre.dispatch_event(WindowEvent::PointerReleased {
            position: LogicalPosition::new(92., 32.),
            button,
        });
        assert!(
            normal < survol && survol < presse,
            "{normal}, {survol}, {presse}"
        );
        assert_eq!(ui.fenetre.get_page(), accio_pc_interface::Page::Acces);
    }
    // Mesurer le halo seul pendant une respiration, hors de la flamme animée.
    let amplitude = || -> Result<u32, String> {
        let mut bas = u32::MAX;
        let mut haut = 0;
        for _ in 0..22 {
            rendu.avancer(Duration::from_millis(100));
            let image = fenetre.take_snapshot().map_err(|e| e.to_string())?;
            let vert = image
                .as_slice()
                .chunks_exact(430)
                .skip(116)
                .take(8)
                .flat_map(|ligne| &ligne[255..271])
                .map(|p| u32::from(p.g))
                .sum::<u32>();
            bas = bas.min(vert);
            haut = haut.max(vert);
        }
        Ok(haut - bas)
    };
    mouvement.set_vivant(true);
    assert!(amplitude()? > 128, "La respiration du halo est figée");
    mouvement.set_reduit(true);
    rendu.avancer(Duration::from_millis(400));
    assert_eq!(
        amplitude()?,
        0,
        "Respiration malgré les animations réduites"
    );
    mouvement.set_reduit(false);
    ui.ouvrir_page(Page::Accueil);
    assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Accueil)]);

    // Contraste de la roue par rapport au fond voisin, quel que soit le thème du PC.
    let roue = || -> Result<Vec<u8>, String> {
        let image = fenetre.take_snapshot().map_err(|e| e.to_string())?;
        Ok(image
            .as_slice()
            .chunks(430)
            .skip(14)
            .take(24)
            .flat_map(|ligne| {
                ligne[366..406]
                    .iter()
                    .map(move |p| p.g.abs_diff(ligne[360].g))
            })
            .collect())
    };
    for theme in [Apparence::Clair, Apparence::Sombre, Apparence::Systeme] {
        if ui.fenetre.get_page() == accio_pc_interface::Page::Reglages {
            ui.ouvrir_page(Page::Accueil);
            assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Accueil)]);
        }
        etat.reglages.apparence = theme;
        ui.appliquer(&etat);
        rendu.avancer(Duration::from_secs(1));
        appui(390., 26.);
        rendu.avancer(Duration::from_millis(30));
        let debut = roue()?;
        rendu.avancer(Duration::from_millis(75));
        let milieu = roue()?;
        assert!(debut.iter().any(|&v| v > 128) && milieu.iter().any(|&v| v > 128));
        assert_ne!(debut, milieu, "La roue doit tourner après le clic");
        rendu.avancer(Duration::from_millis(250));
        assert!(
            roue()?.iter().all(|&v| v == 0),
            "Le fond doit redevenir uniforme"
        );
        assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Reglages)]);
    }
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        fenetre.set_size(PhysicalSize::new(
            (960. * scale_factor) as u32,
            (1520. * scale_factor) as u32,
        ));
        rendu.avancer(Duration::from_secs(1));
        for (y, choix) in [
            (180., ReglageModifie::DemarrerAvecWindows(false)),
            (236., ReglageModifie::IconeNotification(false)),
            (778., ReglageModifie::MajAuto(false)),
        ] {
            clic(770., y);
            assert_eq!(
                actions.0.take(),
                [Commande::Reglage(choix.clone())],
                "interrupteur {y}, échelle {scale_factor}"
            );
            // Un refus du service rétablit la valeur précédente avant le prochain clic.
            ui.appliquer(&etat);
            rendu.avancer(Duration::from_secs(1));
            clic(285., y);
            assert_eq!(
                actions.0.take(),
                [Commande::Reglage(choix)],
                "ligne {y}, échelle {scale_factor}"
            );
            ui.appliquer(&etat);
        }
        for (y, choix) in [
            (292., ReglageModifie::Apparence(Apparence::Sombre)),
            (398., ReglageModifie::Ecran(1)),
            (454., ReglageModifie::Qualite(1)),
        ] {
            clic(760., y);
            // Un nouvel état du service peut arriver pendant que le menu est ouvert.
            ui.appliquer(&etat);
            clic(686., y + 74.);
            assert_eq!(
                actions.0.take(),
                [Commande::Reglage(choix)],
                "sélecteur {y}, échelle {scale_factor}"
            );
        }
        clic(770., 940.);
        assert_eq!(ui.fenetre.get_confirmation(), Confirmation::Protection);
        assert!(actions.0.take().is_empty());
        ui.fenetre.set_confirmation(Confirmation::Aucune);
        clic(746., 834.);
        assert_eq!(actions.0.take(), [Commande::RechercherMaj]);
    }
    Ok(())
}
