//! Vérifie le raccourci et le masquage au niveau des pixels Slint, sans accès réseau.
use accio_pc_interface::{FenetreInstallateur, FenetrePrincipale, Rapports, VuePc, rendu::Rendu};
use slint::platform::{Key, WindowEvent};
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
    let f = FenetrePrincipale::new().map_err(|e| e.to_string())?;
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
    g.set_masquer(false);
    f.hide().map_err(|e| e.to_string())?;
    let i = FenetreInstallateur::new().map_err(|e| e.to_string())?;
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
