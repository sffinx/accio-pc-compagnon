//! Vérifie le raccourci et le masquage au niveau des pixels Slint, sans accès réseau.
use accio_pc_interface::{
    Rapports, VuePc,
    contrat::{ActionInstallation, Commande, Moteur, MoteurInstallation},
    liaison::{Interface, InterfaceInstallation},
    rendu::Rendu,
};

struct HorsLigne;
impl Moteur for HorsLigne {
    fn commande(&self, _: Commande) {}
}
impl MoteurInstallation for HorsLigne {
    fn action(&self, _: ActionInstallation) {}
}
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, PhysicalSize};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

fn raccourci(f: &slint::Window) {
    for text in [Key::Control.into(), Key::Shift.into(), "D".into()] {
        f.dispatch_event(WindowEvent::KeyPressed { text });
    }
    for text in ["D".into(), Key::Shift.into(), Key::Control.into()] {
        f.dispatch_event(WindowEvent::KeyReleased { text });
    }
}

#[test]
fn rapport_au_clavier_et_capture_sans_nom() -> Result<(), String> {
    let rendu = Rendu::installer()?;
    let compagnon = Interface::nouvelle(Rc::new(HorsLigne)).map_err(|e| e.to_string())?;
    let f = &compagnon.fenetre;
    let vues = Rc::new(Cell::new(0));
    let g = f.global::<Rapports>();
    let v = vues.clone();
    g.on_preparer(move || v.set(v.get() + 1));
    f.show().map_err(|e| e.to_string())?;
    f.window().set_size(PhysicalSize::new(900, 620));
    rendu.avancer(Duration::from_secs(1));
    raccourci(f.window());
    assert_eq!(vues.get(), 1, "raccourci du compagnon");
    let photo = |nom: &str| -> Result<Vec<u8>, String> {
        f.set_pc(VuePc {
            nom: nom.into(),
            ..Default::default()
        });
        Ok(f.window()
            .take_snapshot()
            .map_err(|e| e.to_string())?
            .as_bytes()
            .to_vec())
    };
    assert!(photo("ordinateur")? != photo("autre")?);
    g.set_masquer(true);
    assert!(photo("ordinateur")? == photo("autre")?);
    let capture =
        accio_pc_interface::rendu::capturer_fenetre(f.window()).ok_or("Capture absente")?;
    assert!(capture.as_slice().iter().all(|p| p.a == 255));
    assert!(capture.as_slice().iter().any(|p| p.g > 120));
    g.set_capture(slint::Image::from_rgba8(capture));
    g.set_joindre(true);
    g.set_disponible(true);
    g.set_ouvert(true);
    g.set_masquer(false);
    f.window().set_size(PhysicalSize::new(458, 550));
    rendu.avancer(Duration::from_secs(1));
    let image = f.window().take_snapshot().map_err(|e| e.to_string())?;
    assert!(
        image
            .as_slice()
            .chunks(458)
            .skip(200)
            .take(125)
            .any(|l| l[85..375].iter().any(|p| p.g > 90)),
        "L’aperçu de la capture doit être visible"
    );
    // Le libellé et le bouton peuvent rester cliquables même si leur fond est absent.
    let bouton = image.as_slice()[509 * 458 + 214];
    assert!(
        bouton.g > 130 && bouton.g > bouton.r,
        "Bouton d’envoi invisible"
    );
    let demande = Rc::new(Cell::new(None));
    let envoi = demande.clone();
    g.on_envoyer(move |joindre| envoi.set(Some(joindre)));
    let clic = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        f.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        f.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        f.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        rendu.avancer(Duration::from_millis(300));
    };
    clic(401., 144.);
    assert!(!g.get_joindre());
    clic(274., 508.);
    assert_eq!(demande.take(), Some(false));
    clic(401., 144.);
    assert!(g.get_joindre());
    clic(274., 508.);
    assert_eq!(demande.take(), Some(true));
    f.window().dispatch_event(WindowEvent::PointerExited);
    rendu.avancer(Duration::from_millis(300));
    if let Some(d) = std::env::var_os("ACCIO_APERCUS") {
        let d = std::path::PathBuf::from(d);
        rendu.photographier(458., 550., 1., &d.join("rapport.png"))?;
        rendu.photographier(960., 600., 1., &d.join("rapport-large.png"))?;
        g.set_joindre(false);
        rendu.photographier(420., 440., 1., &d.join("rapport-sans.png"))?;
        g.set_disponible(false);
        rendu.photographier(440., 500., 1., &d.join("rapport-local.png"))?;
        g.set_disponible(true);
        g.set_confirmer(true);
        rendu.photographier(420., 440., 1., &d.join("accord.png"))?;
        g.set_confirmer(false);
        g.set_termine(true);
        g.set_retour(
            "Rapport transmis au développeur d’Accio PC.\nRéférence 0123456789abcdef".into(),
        );
        rendu.photographier(458., 550., 1., &d.join("rapport-ok.png"))?;
    }
    g.invoke_fermer();
    assert!(!g.get_ouvert());
    assert_eq!(g.get_capture().size().width, 0);
    g.set_masquer(false);
    f.hide().map_err(|e| e.to_string())?;
    let installation =
        InterfaceInstallation::nouvelle(Rc::new(HorsLigne)).map_err(|e| e.to_string())?;
    let i = &installation.fenetre;
    let v = vues.clone();
    i.global::<Rapports>()
        .on_preparer(move || v.set(v.get() + 1));
    i.show().map_err(|e| e.to_string())?;
    i.window().set_size(PhysicalSize::new(600, 440));
    rendu.avancer(Duration::from_secs(1));
    raccourci(i.window());
    assert_eq!(vues.get(), 2, "raccourci de l’installateur");
    Ok(())
}
