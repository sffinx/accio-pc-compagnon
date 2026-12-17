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
    let position = LogicalPosition::new(126., 570.);
    let button = PointerEventButton::Left;
    fenetre.dispatch_event(WindowEvent::PointerMoved { position });
    fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
    fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
    rendu.avancer(Duration::from_millis(300));
    assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Reglages)]);
    ui.ouvrir_page(Page::Accueil);
    assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Accueil)]);

    // L'utilisateur avait choisi le thème du système.
    etat.reglages.apparence = Apparence::Systeme;
    ui.appliquer(&etat);
    ui.ouvrir_page(Page::Reglages);
    assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Reglages)]);
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        fenetre.set_size(PhysicalSize::new(
            (960. * scale_factor) as u32,
            (1520. * scale_factor) as u32,
        ));
        rendu.avancer(Duration::from_secs(1));
        let clic = |x, y| {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            fenetre.dispatch_event(WindowEvent::PointerMoved { position });
            fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
            fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
            rendu.avancer(Duration::from_millis(300));
        };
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
