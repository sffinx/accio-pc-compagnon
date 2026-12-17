use accio_pc_interface::{
    contrat::{Commande, Moteur},
    liaison::Interface,
    rendu::Rendu,
    simulation::etat_base,
};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, PhysicalSize};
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
    for echelle in [1.0, 1.25, 1.5, 2.0] {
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
                for texte in ["A", "\n"] {
                    fenetre.dispatch_event(WindowEvent::KeyPressed { text: texte.into() });
                    fenetre.dispatch_event(WindowEvent::KeyReleased { text: texte.into() });
                }
                let commandes = actions.0.take();
                assert!(
                    matches!(commandes.as_slice(), [Commande::ActiverLicence(code)] if code.0 == "A"),
                    "{echelle} {etape} {commandes:?}"
                );
            }
        }
    }
    Ok(())
}
