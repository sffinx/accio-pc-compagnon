use accio_pc_interface::{
    contrat::{Acces, Association, Commande, EtapeAssociation, Moteur, Page},
    horloge,
    liaison::Interface,
    rendu::Rendu,
    simulation::{MAINTENANT, etat_base},
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
struct Actions(RefCell<Vec<Commande>>);

impl Moteur for Actions {
    fn commande(&self, commande: Commande) {
        self.0.borrow_mut().push(commande);
    }
}

#[test]
fn premier_appareil_renouvellement_et_fin_sans_ouvrir_de_session() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    horloge::figer(Some(MAINTENANT));
    let actions = Rc::new(Actions::default());
    let ui = Interface::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
    let f = &ui.fenetre;
    let fenetre = f.window();
    let mut etat = etat_base();
    etat.appareils.clear();
    etat.acces = Acces::Desactive;
    ui.appliquer(&etat);
    f.show().map_err(|e| e.to_string())?;
    fenetre.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let clic = |x, y| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerMoved { position });
        fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
        fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
        rendu.avancer(Duration::from_millis(300));
    };
    for echelle in [1.0, 1.25, 1.5, 2.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: echelle,
        });
        fenetre.set_size(PhysicalSize::new(
            (960. * echelle) as u32,
            (600. * echelle) as u32,
        ));
        rendu.avancer(Duration::from_secs(1));
        assert!(actions.0.take().is_empty());
        clic(480., 309.);
        assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Association)]);
        let code = Association {
            etape: EtapeAssociation::Attente,
            code: "K7F2-9QXM-4TRD".into(),
            qr_svg: r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><circle cx="16" cy="16" r="8"/></svg>"#.into(),
            expire_a: MAINTENANT + 10,
            appareil: "Tablette".into(),
        };
        horloge::figer(Some(MAINTENANT));
        etat.association = Some(code.clone());
        ui.appliquer(&etat);
        assert_eq!(f.get_association().code.as_str(), "K7F2 9QXM 4TRD");
        assert!(f.get_association().qr.size().width > 0);
        horloge::figer(Some(code.expire_a));
        ui.appliquer(&etat);
        assert_eq!(
            f.get_association().etape,
            accio_pc_interface::EtapeAssociation::Expiree
        );
        assert!(f.get_association().code.is_empty());
        assert_eq!(f.get_association().qr.size().width, 0);
        horloge::figer(Some(MAINTENANT));
        for etape in [
            EtapeAssociation::Expiree,
            EtapeAssociation::Bloquee,
            EtapeAssociation::Impossible,
        ] {
            etat.association = Some(Association {
                etape,
                ..code.clone()
            });
            ui.appliquer(&etat);
            rendu.avancer(Duration::from_millis(300));
            assert!(f.get_association().code.is_empty());
            assert_eq!(f.get_association().qr.size().width, 0);
            clic(260., 312.);
            assert_eq!(actions.0.take(), [Commande::NouveauCode]);
        }
        // Le bouton a conservé le focus. Entrée doit avoir le même effet.
        let text = slint::SharedString::from("\n");
        fenetre.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        fenetre.dispatch_event(WindowEvent::KeyReleased { text });
        assert_eq!(actions.0.take(), [Commande::NouveauCode]);
        etat.association = Some(Association {
            etape: EtapeAssociation::Reussie,
            ..code
        });
        ui.appliquer(&etat);
        rendu.avancer(Duration::from_millis(300));
        assert!(actions.0.take().is_empty());
        assert!(f.get_association().code.is_empty());
        if let Some(d) = std::env::var_os("ACCIO_APERCUS") {
            rendu.photographier(
                960.,
                600.,
                echelle,
                &std::path::PathBuf::from(d).join(format!("fin-{echelle}.png")),
            )?;
        }
        clic(480., 436.);
        assert_eq!(actions.0.take(), [Commande::PageOuverte(Page::Accueil)]);
        etat.association = None;
        ui.appliquer(&etat);
    }
    horloge::figer(None);
    Ok(())
}
