use accio_pc_interface::{
    contrat::{
        ActionInstallation as Action, EcranInstallation as Ecran, ModeInstallation as Mode,
        MoteurInstallation,
    },
    liaison::InterfaceInstallation,
    rendu::Rendu,
    simulation::installation,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
struct Assistant(RefCell<Vec<Action>>);

impl MoteurInstallation for Assistant {
    fn action(&self, action: Action) {
        self.0.borrow_mut().push(action);
    }
}

#[test]
fn respecter_le_consentement_et_ne_proposer_que_la_prochaine_etape() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    let actions = Rc::new(Assistant::default());
    let ui = InterfaceInstallation::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
    let fenetre = ui.fenetre.window();
    let mut etat = installation(Mode::Installation, Ecran::Bienvenue);
    etat.avec_activation = true;
    ui.appliquer(&etat);
    ui.fenetre.show().map_err(|e| e.to_string())?;
    fenetre.dispatch_event(WindowEvent::WindowActiveChanged(true));
    fenetre.set_size(PhysicalSize::new(600, 440));
    let clic = |x, y| {
        rendu.avancer(Duration::from_millis(350));
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerMoved { position });
        fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
        fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
        actions.0.take()
    };
    assert_eq!(clic(300., 308.), [Action::Lancer]);
    etat.ecran = Ecran::AccordCertificat;
    ui.appliquer(&etat);
    // Avant tout déploiement, refuser ferme simplement l’assistant.
    assert_eq!(clic(354., 335.), [Action::Fermer]);
    assert_eq!(clic(240., 335.), [Action::AccepterCertificat]);
    etat.ecran = Ecran::Termine;
    // Un état périmé ne doit pas ouvrir une association si l’activation est nécessaire.
    etat.activation_requise = true;
    ui.appliquer(&etat);
    assert_eq!(clic(300., 322.), [Action::Ouvrir]);
    etat.activation_requise = false;
    ui.appliquer(&etat);
    assert_eq!(clic(300., 313.), [Action::Associer]);
    etat.proposer_association = false;
    ui.appliquer(&etat);
    assert_eq!(clic(300., 296.), [Action::Ouvrir]);
    etat.mode = Mode::MiseAJour;
    etat.proposer_association = true;
    ui.appliquer(&etat);
    assert_eq!(clic(300., 296.), [Action::Ouvrir]);
    Ok(())
}
