use accio_pc_interface::{
    contrat::{Commande, Moteur},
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
struct Actions(RefCell<Vec<Commande>>);

impl Moteur for Actions {
    fn commande(&self, commande: Commande) {
        self.0.borrow_mut().push(commande);
    }
}

#[test]
fn ouvrir_le_formulaire_apres_le_demarrage_et_reprendre_la_saisie() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    let actions = Rc::new(Actions::default());
    let ui = Interface::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
    let mut etat = etat_base();
    ui.appliquer(&etat);
    ui.fenetre.show().map_err(|e| e.to_string())?;
    let fenetre = ui.fenetre.window();
    fenetre.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let taper = |texte: &str| {
        for caractere in texte.chars() {
            let text = slint::SharedString::from(caractere.to_string());
            fenetre.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            fenetre.dispatch_event(WindowEvent::KeyReleased { text });
        }
    };
    let clic = |x, y| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerMoved { position });
        fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
        fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
        rendu.avancer(Duration::from_millis(32));
    };
    for echelle in [1.0, 1.25, 1.5, 2.0, 3.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: echelle,
        });
        fenetre.set_size(PhysicalSize::new(
            (960. * echelle) as u32,
            (640. * echelle) as u32,
        ));
        for etape in ["initiale", "verification", "invalide", "active"] {
            etat.licence.etat = etape.into();
            etat.licence.autorise = etape == "active";
            ui.appliquer(&etat);
            let png =
                std::env::temp_dir().join(format!("accio-activation-{}.png", std::process::id()));
            rendu.photographier(960., 640., echelle, &png)?;
            std::fs::remove_file(png).map_err(|e| e.to_string())?;
            rendu.avancer(Duration::from_millis(32));
            assert_eq!(ui.fenetre.get_activation_requise(), etape != "active");
            if matches!(etape, "initiale" | "invalide") {
                taper("A\n");
                assert!(actions.0.take().is_empty(), "Saisie incomplète envoyée");
                taper("BCDEFGHIJKLMNOPQRSTUVWXYZ\n");
                let commandes = actions.0.take();
                assert!(
                    matches!(commandes.as_slice(), [Commande::ActiverLicence(code)] if code.0 == "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
                    "{echelle} {etape} {commandes:?}"
                );
            } else if etape == "verification" {
                taper("\n");
                assert!(actions.0.take().is_empty());
            } else {
                assert_eq!(ui.fenetre.get_bref(), "Licence activée");
            }
        }
        fenetre.set_size(PhysicalSize::new(
            (420. * echelle) as u32,
            (440. * echelle) as u32,
        ));
        let mut afficher = |etape: &str| -> Result<(), String> {
            etat.licence.etat = etape.into();
            etat.licence.autorise = etape == "active";
            ui.appliquer(&etat);
            let png =
                std::env::temp_dir().join(format!("accio-formulaire-{}.png", std::process::id()));
            rendu.photographier(420., 440., echelle, &png)?;
            std::fs::remove_file(png).map_err(|e| e.to_string())?;
            rendu.avancer(Duration::from_millis(32));
            Ok(())
        };
        afficher("initiale")?;
        rendu.presse_papiers("zz0");
        clic(350., 271.);
        taper("\n");
        assert!(actions.0.take().is_empty());
        let exemple = "abcde-fghij klmno-pqrst-uvwx27";
        rendu.presse_papiers(exemple);
        clic(350., 271.);
        taper("\n");
        let demandes = actions.0.take();
        assert!(
            matches!(demandes.as_slice(), [Commande::ActiverLicence(c)] if c.0 == exemple),
            "Collage à {echelle} : {demandes:?}"
        );
        afficher("verification")?;
        afficher("connexion")?;
        taper("\n");
        let demandes = actions.0.take();
        assert!(
            matches!(demandes.as_slice(), [Commande::ActiverLicence(c)] if c.0 == exemple),
            "Reprise réseau à {echelle} : {demandes:?}"
        );
        afficher("expiree")?;
        clic(216., 275.);
        let demandes = actions.0.take();
        assert!(
            matches!(demandes.as_slice(), [Commande::ActiverLicence(c)] if c.0.is_empty()),
            "Renouvellement à {echelle} : {demandes:?}"
        );
        clic(121., 322.);
        rendu.avancer(Duration::from_millis(60));
        taper("ABCDEFGHIJKLMNOPQRSTUVWXYZ\n");
        let demandes = actions.0.take();
        assert!(
            matches!(demandes.as_slice(), [Commande::ActiverLicence(c)] if c.0 == "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            "Autre code à {echelle} : {demandes:?}"
        );
        afficher("active")?;
    }
    Ok(())
}
