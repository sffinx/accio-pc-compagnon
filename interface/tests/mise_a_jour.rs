use accio_pc_interface::{
    Confirmation,
    contrat::{Commande, EtatMaj, EtatPc, Moteur},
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

// La fenêtre réelle n'a pas la barre de titre de 40 px des maquettes.
#[test]
fn reprendre_une_mise_a_jour_obligatoire_au_premier_clic() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    let actions = Rc::new(Observateur::default());
    let ui = Interface::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
    let fenetre = ui.fenetre.window();
    ui.fenetre.show().map_err(|e| e.to_string())?;
    let mut etat = etat_base();
    etat.maj.obligatoire = true;
    let reessayer = LogicalPosition::new(400., 422.);
    let installer = LogicalPosition::new(480., 410.);
    let button = PointerEventButton::Left;

    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        fenetre.set_size(PhysicalSize::new(
            (960. * scale_factor) as u32,
            (640. * scale_factor) as u32,
        ));
        // Une confirmation ouverte avant le blocage ne doit pas recouvrir la mise à jour.
        ui.fenetre.set_confirmation(Confirmation::Reinitialiser);
        for (phase, offre, position, attendu) in [
            (
                EtatMaj::Erreur,
                false,
                reessayer,
                Some(Commande::RechercherMaj),
            ),
            (EtatMaj::Recherche, false, reessayer, None),
            (EtatMaj::HorsLigne, false, installer, None),
            (EtatMaj::ApresSession, true, installer, None),
            (
                EtatMaj::Disponible,
                true,
                installer,
                Some(Commande::InstallerMaj),
            ),
            (EtatMaj::Telechargement, true, installer, None),
            (
                EtatMaj::Erreur,
                true,
                reessayer,
                Some(Commande::InstallerMaj),
            ),
            (EtatMaj::Installation, true, installer, None),
        ] {
            etat.pc = if phase == EtatMaj::ApresSession {
                EtatPc::Session
            } else {
                EtatPc::Pret
            };
            etat.session = (etat.pc == EtatPc::Session).then(|| "Téléphone".to_owned());
            etat.maj.etat = phase;
            etat.maj.nouvelle = offre.then(|| "1.2.3".to_owned());
            ui.appliquer(&etat);
            rendu.avancer(Duration::from_secs(1));
            assert_eq!(ui.fenetre.get_confirmation(), Confirmation::Aucune);
            fenetre.dispatch_event(WindowEvent::PointerMoved { position });
            fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
            assert!(
                actions.0.borrow().is_empty(),
                "{phase:?}, échelle {scale_factor}"
            );
            fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
            assert_eq!(
                actions.0.take().as_slice(),
                attendu.as_slice(),
                "{phase:?}, offre {offre}, échelle {scale_factor}"
            );
        }
    }
    Ok(())
}
