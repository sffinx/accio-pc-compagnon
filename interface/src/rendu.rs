//! Rendu sans écran, image par image, pour vérifier chaque état de l'interface.
//! Le même moteur de rendu logiciel que la vraie fenêtre : ce que montre l'image est ce que voit l'utilisateur.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{PhysicalSize, PlatformError};

/// Le moteur logiciel 1.16 copie les trois composantes RVB, mais laisse
/// l’alpha à zéro. L’aperçu et le PNG partagent la même fenêtre opaque.
pub fn capturer_fenetre(
    fenetre: &slint::Window,
) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let mut image = fenetre.take_snapshot().ok()?;
    for pixel in image.make_mut_slice() {
        pixel.a = 255;
    }
    Some(image)
}

struct PlateformeImages {
    fenetre: RefCell<Option<Rc<MinimalSoftwareWindow>>>,
    temps: Rc<Cell<Duration>>,
    presse_papiers: RefCell<Option<String>>,
}

impl Platform for PlateformeImages {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let fenetre = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        *self.fenetre.borrow_mut() = Some(fenetre.clone());
        Ok(fenetre)
    }

    fn duration_since_start(&self) -> Duration {
        self.temps.get()
    }
}

/// Moteur de rendu d'images. Une seule instance par processus (la plateforme Slint est globale).
pub struct Rendu {
    plateforme: Rc<PlateformeImages>,
}

struct Relais(Rc<PlateformeImages>);

impl Platform for Relais {
    fn clipboard_text(&self, _: slint::platform::Clipboard) -> Option<String> {
        self.0.presse_papiers.borrow().clone()
    }
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        self.0.create_window_adapter()
    }
    fn duration_since_start(&self) -> Duration {
        self.0.duration_since_start()
    }
}

impl Rendu {
    pub fn installer() -> Result<Self, String> {
        let plateforme = Rc::new(PlateformeImages {
            fenetre: RefCell::new(None),
            temps: Rc::new(Cell::new(Duration::ZERO)),
            presse_papiers: RefCell::default(),
        });
        slint::platform::set_platform(Box::new(Relais(plateforme.clone())))
            .map_err(|e| format!("plateforme de rendu : {e:?}"))?;
        Ok(Self { plateforme })
    }

    /// Presse-papiers du banc de rendu, sans accès à celui de Windows.
    pub fn presse_papiers(&self, texte: &str) {
        *self.plateforme.presse_papiers.borrow_mut() = Some(texte.to_owned());
    }

    /// Avance l'horloge des animations (les transitions se terminent, les flammes bougent).
    pub fn avancer(&self, duree: Duration) {
        self.plateforme
            .temps
            .set(self.plateforme.temps.get() + duree);
        slint::platform::update_timers_and_animations();
    }

    /// Dessine la dernière fenêtre créée à la taille logique donnée et à l'échelle donnée, puis l'écrit en PNG.
    pub fn photographier(
        &self,
        largeur: f32,
        hauteur: f32,
        echelle: f32,
        fichier: &Path,
    ) -> Result<(), String> {
        let fenetre = self
            .plateforme
            .fenetre
            .borrow()
            .clone()
            .ok_or("aucune fenêtre à dessiner")?;
        fenetre.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: echelle,
        });
        let l = (largeur * echelle).round() as u32;
        let h = (hauteur * echelle).round() as u32;
        fenetre.set_size(PhysicalSize::new(l, h));
        self.avancer(Duration::from_secs(1));
        let mut tampon = vec![PremultipliedRgbaColor::default(); (l * h) as usize];
        fenetre.request_redraw();
        fenetre.draw_if_needed(|r| {
            r.render(&mut tampon, l as usize);
        });
        let mut octets = Vec::with_capacity(tampon.len() * 4);
        for p in &tampon {
            let a = p.alpha as u32;
            let d = |c: u8| {
                if a == 0 {
                    0
                } else {
                    ((c as u32 * 255 + a / 2) / a).min(255) as u8
                }
            };
            octets.extend_from_slice(&[d(p.red), d(p.green), d(p.blue), p.alpha]);
        }
        if let Some(dossier) = fichier.parent() {
            std::fs::create_dir_all(dossier).map_err(|e| format!("{}: {e}", dossier.display()))?;
        }
        let f =
            std::fs::File::create(fichier).map_err(|e| format!("{}: {e}", fichier.display()))?;
        let mut e = png::Encoder::new(std::io::BufWriter::new(f), l, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.set_pixel_dims(Some(png::PixelDimensions {
            xppu: (3780.0 * echelle) as u32,
            yppu: (3780.0 * echelle) as u32,
            unit: png::Unit::Meter,
        }));
        let mut w = e.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&octets).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrat::{
        ActionInstallation as Action, EcranInstallation as Ecran, ModeInstallation,
        MoteurInstallation,
    };
    use crate::liaison::InterfaceInstallation;
    use slint::platform::PointerEventButton;
    use slint::{ComponentHandle, LogicalPosition};

    #[derive(Default)]
    struct Observateur(RefCell<Vec<Action>>);

    impl MoteurInstallation for Observateur {
        fn action(&self, action: Action) {
            self.0.borrow_mut().push(action);
        }
    }

    #[test]
    fn ouvrir_un_menu_ne_repeint_pas_deux_fois_la_carte() -> Result<(), String> {
        struct SansService;
        impl crate::contrat::Moteur for SansService {
            fn commande(&self, _: crate::contrat::Commande) {}
        }
        let rendu = Rendu::installer()?;
        let ui =
            crate::liaison::Interface::nouvelle(Rc::new(SansService)).map_err(|e| e.to_string())?;
        ui.appliquer(&crate::simulation::etat_base());
        ui.ouvrir_page(crate::contrat::Page::Reglages);
        ui.fenetre.show().map_err(|e| e.to_string())?;
        let fenetre = rendu
            .plateforme
            .fenetre
            .borrow()
            .clone()
            .ok_or("Fenêtre absente")?;
        fenetre.set_size(PhysicalSize::new(960, 1000));
        rendu.avancer(Duration::from_secs(1));
        let mut pixels = vec![PremultipliedRgbaColor::default(); 960 * 1000];
        let dessiner = |pixels: &mut [PremultipliedRgbaColor]| {
            fenetre.draw_if_needed(|r| {
                r.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                r.render(pixels, 960);
            })
        };
        assert!(dessiner(&mut pixels));
        let couleurs = |pixels: &[PremultipliedRgbaColor]| {
            pixels
                .chunks_exact(960)
                .skip(277)
                .take(34)
                .flat_map(|l| l[554..690].iter().map(|p| (p.red, p.green, p.blue)))
                .collect::<Vec<_>>()
        };
        let avant = couleurs(&pixels);
        let position = LogicalPosition::new(760., 292.);
        let button = PointerEventButton::Left;
        fenetre.dispatch_event(WindowEvent::PointerMoved { position });
        fenetre.dispatch_event(WindowEvent::PointerPressed { position, button });
        fenetre.dispatch_event(WindowEvent::PointerReleased { position, button });
        rendu.avancer(Duration::from_millis(250));
        assert!(dessiner(&mut pixels));
        assert!(
            couleurs(&pixels) == avant,
            "Surimpression au-dessus du menu"
        );
        assert!(
            pixels
                .chunks_exact(960)
                .skip(320)
                .take(26)
                .any(|l| l[585..740].iter().any(|p| p.green > 140)),
            "Menu absent"
        );
        Ok(())
    }

    #[test]
    fn chaque_ecran_reagit_au_premier_clic() -> Result<(), String> {
        let rendu = Rendu::installer()?;
        let actions = Rc::new(Observateur::default());
        let ui = InterfaceInstallation::nouvelle(actions.clone()).map_err(|e| e.to_string())?;
        let fenetre = ui.fenetre.window();
        ui.fenetre.show().map_err(|e| e.to_string())?;
        fenetre.set_size(PhysicalSize::new(600, 440));
        let bouton = PointerEventButton::Left;
        for (ecran, x, y, attendu) in [
            (Ecran::Bienvenue, 300.0, 284.0, Action::Lancer),
            (
                Ecran::AccordCertificat,
                248.0,
                326.0,
                Action::AccepterCertificat,
            ),
            (
                Ecran::AccordPolitique,
                248.0,
                316.0,
                Action::Politique(false),
            ),
        ] {
            ui.appliquer(&crate::simulation::installation(
                ModeInstallation::Installation,
                ecran,
            ));
            rendu.avancer(Duration::from_secs(1));
            let position = LogicalPosition::new(x, y);
            fenetre.dispatch_event(WindowEvent::PointerMoved { position });
            fenetre.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: bouton,
            });
            assert!(actions.0.borrow().is_empty());
            fenetre.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: bouton,
            });
            assert_eq!(actions.0.take(), [attendu]);
        }
        Ok(())
    }
}
