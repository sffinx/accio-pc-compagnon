//! Orchestration locale commune à l'assistant et au bureau. Les envois sont sérialisés
//! hors du fil Slint. Seuls les champs de Contexte peuvent quitter le compte.
use crate::{Rapports, contrat::*};
use accio_pc::telemetrie::{Contexte, Domaine, Etat, Evenement, File};
use slint::{ComponentHandle, Global, Image};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

// Une panique ne doit ni lancer le réseau ni lire les données d’une autre application.
// Le marqueur ne contient ni pile, ni nom de fichier, ni texte de la panique.
pub fn surveiller_arret() {
    let Ok(file) = File::compte() else { return };
    let precedent = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |cause| {
        let _ = file.marquer_plantage();
        precedent(cause);
    }));
}

/// Le chemin d’erreur ne dépend ni du service ni de la création d’une fenêtre Slint.
pub fn echec_demarrage() {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_YESNO, MessageBoxW,
    };
    use windows::core::{HSTRING, w};
    let Ok(file) = File::compte() else { return };
    let mut contexte = Contexte::default();
    contexte.noter(Evenement::nouveau(Domaine::Demarrage, Etat::Echec, None));
    let cible = file.hote();
    let action = match &cible {
        Some(_) => {
            "Envoyer un rapport de diagnostic au développeur d’Accio PC, sans capture d’écran ?"
                .to_string()
        }
        None => "Enregistrer un rapport de diagnostic sur ce PC ?".into(),
    };
    let message = HSTRING::from(format!(
        "Accio PC n’a pas pu démarrer. Relancez l’application ou utilisez l’installateur pour la réparer.\n\n{action}"
    ));
    // SÛRETÉ : les deux chaînes UTF-16 restent en vie jusqu’au retour de Windows.
    let choix = unsafe {
        MessageBoxW(
            None,
            &message,
            w!("Accio PC"),
            MB_YESNO | MB_ICONERROR | MB_DEFBUTTON2,
        )
    };
    if choix == IDYES {
        let resultat = manuel(&file, contexte, None, cible)
            .unwrap_or_else(|e| format!("Le rapport n’a pas pu être enregistré. {e}"));
        // SÛRETÉ : Windows copie la chaîne pendant cet appel synchrone.
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(resultat),
                w!("Accio PC"),
                MB_ICONINFORMATION,
            )
        };
    }
}

enum Travail {
    Manuel(Contexte, Option<Vec<u8>>, Option<String>),
    Auto(Contexte, String),
    Actualiser,
    Reprise,
}
struct Retour {
    cible: Option<String>,
    resultat: Option<Result<String, String>>,
}

fn manuel(
    file: &File,
    c: Contexte,
    png: Option<&[u8]>,
    cible: Option<String>,
) -> Result<String, String> {
    if cible.is_none() {
        let p = file.exporter(c, png)?;
        return Ok(format!(
            "Rapport enregistré sur ce PC uniquement.\n{}",
            p.display()
        ));
    }
    if file.hote() != cible {
        return Err(
            "Le service d’envoi a changé. Rouvrez le rapport pour confirmer l’envoi.".into(),
        );
    }
    let id = file.deposer(
        c,
        png,
        false,
        cible.as_deref().ok_or("Envoi indisponible.")?,
    )?;
    Ok(if file.reprendre().is_ok_and(|recus| recus.contains(&id)) {
        format!("Rapport transmis au développeur d’Accio PC.\nRéférence {id}")
    } else {
        "Rapport en attente. Accio PC réessaiera pendant 72 h dès que la connexion sera rétablie."
            .into()
    })
}

fn capture(f: &slint::Window) -> Option<(Image, Vec<u8>)> {
    let pixels = crate::rendu::capturer_fenetre(f)?;
    if pixels.width() == 0 || pixels.height() == 0 || pixels.as_bytes().len() > 40_000_000 {
        return None;
    }
    let mut png = Vec::new();
    // La pièce jointe et l’image affichée doivent rester identiques.
    {
        let mut encodeur = png::Encoder::new(&mut png, pixels.width(), pixels.height());
        encodeur.set_color(png::ColorType::Rgba);
        encodeur.set_depth(png::BitDepth::Eight);
        let mut w = encodeur.write_header().ok()?;
        w.write_image_data(pixels.as_bytes()).ok()?;
        w.finish().ok()?;
    }
    if png.len() > 1_000_000 {
        return None;
    }
    Some((Image::from_rgba8(pixels), png))
}

pub(crate) struct Suivi {
    derniere_mesure: std::cell::Cell<i64>,
    contexte: Rc<RefCell<Contexte>>,
    file: File,
    canal: SyncSender<Travail>,
    _surveillance: slint::Timer,
}

impl Suivi {
    pub fn ouvrir<T: ComponentHandle + 'static>(
        f: &T,
        autoriser_capture: fn(&T) -> bool,
    ) -> Result<Self, String>
    where
        for<'a> Rapports<'a>: Global<'a, T>,
    {
        let file = File::compte()?;
        let (canal, rx) = mpsc::sync_channel(8);
        let (retour, messages) = mpsc::channel();
        let travail = file.clone();
        std::thread::spawn(move || {
            let _ = travail.reprendre();
            let _ = retour.send(Retour {
                cible: travail.hote(),
                resultat: None,
            });
            loop {
                let t = match rx.recv_timeout(Duration::from_secs(60)) {
                    Ok(t) => t,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => Travail::Reprise,
                };
                let resultat = match t {
                    Travail::Manuel(c, image, h) => Some(manuel(&travail, c, image.as_deref(), h)),
                    Travail::Auto(c, h) => {
                        if travail.hote().as_ref() == Some(&h)
                            && travail.autorise()
                            && travail.deposer(c, None, true, &h).is_ok()
                        {
                            let _ = travail.reprendre();
                        }
                        None
                    }
                    Travail::Reprise => {
                        if travail.en_attente() || travail.autorise() {
                            let _ = travail.reprendre();
                        }
                        None
                    }
                    Travail::Actualiser => {
                        let _ = travail.reprendre();
                        None
                    }
                };
                if retour
                    .send(Retour {
                        cible: travail.hote(),
                        resultat,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let contexte = Rc::new(RefCell::new(Contexte::default()));
        let pieces = Rc::new(RefCell::new(None));
        let g = f.global::<Rapports>();
        let cible = Rc::new(RefCell::new(file.hote()));
        g.set_disponible(cible.borrow().is_some());
        g.set_automatique(file.autorise());
        g.on_oublier_capture({
            let pieces = pieces.clone();
            move || *pieces.borrow_mut() = None
        });
        g.on_preparer({
            let tx = canal.clone();
            let faible = f.as_weak();
            let pieces = pieces.clone();
            move || {
                let Some(f) = faible.upgrade() else { return };
                let g = f.global::<Rapports>();
                if g.get_ouvert() {
                    return;
                }
                let _ = tx.try_send(Travail::Actualiser);
                g.set_masquer(true);
                let image = autoriser_capture(&f).then(|| capture(f.window())).flatten();
                g.set_masquer(false);
                g.set_termine(false);
                g.set_joindre(image.is_some());
                g.set_echec(false);
                g.set_retour(slint::SharedString::default());
                g.set_capture(image.as_ref().map(|(i, _)| i.clone()).unwrap_or_default());
                *pieces.borrow_mut() = image.map(|(_, octets)| octets);
                g.set_ouvert(true);
            }
        });
        g.on_consentir({
            let faible = f.as_weak();
            let file = file.clone();
            let cible = cible.clone();
            move |v| {
                let Some(f) = faible.upgrade() else { return };
                let g = f.global::<Rapports>();
                let accord = if v {
                    cible
                        .borrow()
                        .as_deref()
                        .ok_or_else(|| "Envoi indisponible.".to_string())
                        .and_then(|h| file.consentir(Some(h)))
                } else {
                    file.consentir(None)
                };
                if accord.is_err() {
                    g.set_echec(true);
                    g.set_retour(
                        "Votre choix n’a pas été enregistré. Vérifiez votre connexion, puis réessayez."
                            .into(),
                    );
                    g.set_termine(true);
                    g.set_ouvert(true);
                }
                g.set_automatique(file.autorise());
            }
        });
        g.on_envoyer({
            let faible = f.as_weak();
            let tx = canal.clone();
            let c = contexte.clone();
            let cible = cible.clone();
            move |joindre| {
                let Some(f) = faible.upgrade() else { return };
                let g = f.global::<Rapports>();
                if g.get_attente() || g.get_termine() {
                    return;
                }
                let image = if joindre {
                    pieces.borrow().clone()
                } else {
                    None
                };
                if tx
                    .try_send(Travail::Manuel(
                        c.borrow().clone(),
                        image,
                        cible.borrow().clone(),
                    ))
                    .is_ok()
                {
                    g.set_attente(true);
                } else {
                    g.set_retour(
                        "Le service de diagnostic est occupé. Réessayez dans un instant.".into(),
                    );
                }
            }
        });
        let surveillance = slint::Timer::default();
        let faible = f.as_weak();
        let controle = file.clone();
        surveillance.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            move || {
                let Some(f) = faible.upgrade() else { return };
                let g = f.global::<Rapports>();
                while let Ok(r) = messages.try_recv() {
                    let en_preparation = g.get_ouvert() && !g.get_attente() && !g.get_termine();
                    if *cible.borrow() != r.cible && (g.get_confirmer() || en_preparation) {
                        g.set_confirmer(false);
                        g.set_echec(true);
                        g.set_ouvert(true);
                        g.set_termine(true);
                        g.set_retour("Le service d’envoi a changé. Rouvrez le rapport pour confirmer l’envoi.".into());
                    }
                    *cible.borrow_mut() = r.cible;
                    g.set_disponible(cible.borrow().is_some());
                    g.set_automatique(controle.autorise());
                    if let Some(resultat) = r.resultat {
                        g.set_attente(false);
                        g.set_termine(resultat.is_ok());
                        g.set_echec(resultat.is_err());
                        g.set_retour(
                            resultat
                                .unwrap_or_else(|e| format!("Rapport non envoyé. {e}"))
                                .into(),
                        );
                    }
                }
            },
        );
        Ok(Self {
            derniere_mesure: std::cell::Cell::new(accio_pc::ecran_session::maintenant()),
            contexte,
            file,
            canal,
            _surveillance: surveillance,
        })
    }
    fn noter(&self, d: Domaine, e: Etat, code: Option<i64>) {
        let mut c = self.contexte.borrow_mut();
        if c.noter(Evenement::nouveau(d, e, code))
            && e == Etat::Echec
            && self.file.autorise()
            && let Some(h) = self.file.hote()
        {
            let _ = self.canal.try_send(Travail::Auto(c.clone(), h));
        }
    }
    pub fn bureau(&self, app: &EtatApp) {
        {
            let mut c = self.contexte.borrow_mut();
            c.service = app.pc != EtatPc::Indisponible;
            c.session = app.pc == EtatPc::Session;
            c.distant = matches!(app.acces, Acces::Actif { .. });
            c.mise_a_jour_obligatoire = app.maj.obligatoire;
            c.mise_a_jour_auto = app.reglages.maj_auto;
            c.qualite = (!app.reglages.qualite.options.is_empty())
                .then_some(app.reglages.qualite.index as u32);
            c.version = app
                .maj
                .version
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .and_then(|v| v.try_into().ok());
        }
        // Une mesure du téléphone ne doit jamais être réutilisée dans un rapport ultérieur.
        if let Some((instant, mobile, encodage)) = app.mesures_mobile
            && instant > self.derniere_mesure.get()
        {
            self.derniere_mesure.set(instant);
            if self.file.autorise()
                && let Some(h) = self.file.hote()
            {
                let mut c = self.contexte.borrow().clone();
                c.mobile = Some(mobile);
                c.encodage = encodage;
                c.noter(Evenement {
                    domaine: Domaine::Session,
                    etat: Etat::Echec,
                    code: None,
                    instant: instant as u64,
                });
                let _ = self.canal.try_send(Travail::Auto(c, h));
            }
        }
        let (d, e) = match app.pc {
            EtatPc::Pret => (Domaine::Compagnon, Etat::Pret),
            EtatPc::Session => (Domaine::Session, Etat::Session),
            EtatPc::Indisponible => (Domaine::Service, Etat::Echec),
            EtatPc::EchecReparation => (Domaine::Reparation, Etat::Echec),
            EtatPc::HorsLigne => (Domaine::Reseau, Etat::HorsLigne),
            EtatPc::Demarrage => (Domaine::Demarrage, Etat::Demarrage),
            EtatPc::Pause => (Domaine::Compagnon, Etat::Pause),
            EtatPc::Reparation => (Domaine::Reparation, Etat::EnCours),
        };
        if app.maj.etat == EtatMaj::Installation {
            self.noter(Domaine::MiseAJour, Etat::EnCours, None);
        } else if let Some(code) = app.licence.code {
            self.noter(Domaine::Compagnon, Etat::Echec, Some(code));
        } else if app.maj.etat == EtatMaj::Erreur {
            self.noter(Domaine::MiseAJour, Etat::Echec, None);
        } else {
            self.noter(d, e, None);
        }
    }
    pub fn installation(&self, app: &EtatInstallation) {
        use EcranInstallation as E;
        let mut d = match app.mode {
            ModeInstallation::Installation => Domaine::Installation,
            ModeInstallation::Reparation => Domaine::Reparation,
            ModeInstallation::MiseAJour => Domaine::MiseAJour,
            ModeInstallation::Desinstallation => Domaine::Desinstallation,
        };
        let mut code = None;
        let e = match &app.ecran {
            E::Probleme(p) => {
                if matches!(p, Probleme::PiloteRefuse { .. }) {
                    d = Domaine::Pilote;
                }
                if let Probleme::PiloteRefuse { code: Some(v) }
                | Probleme::Interrompue { code: Some(v) } = p
                {
                    code = v
                        .strip_prefix("0x")
                        .and_then(|s| i64::from_str_radix(s, 16).ok())
                        .or_else(|| v.parse().ok());
                }
                Etat::Echec
            }
            E::AccordRefuse => Etat::Refus,
            E::Termine | E::Desinstalle => Etat::Termine,
            E::Progression => Etat::EnCours,
            _ => Etat::Demarrage,
        };
        self.noter(d, e, code);
    }
}
