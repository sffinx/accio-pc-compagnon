//! Branche le contrat (`contrat`) sur les fenêtres Slint : état → propriétés, rappels → commandes.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};

use crate::contrat::{self as c, Commande, Moteur, MoteurInstallation};
use crate::textes::{self, BoutonProbleme};
use crate::{horloge, systeme};

/// 14 derniers jours de l'accès partout : rappel en rouge
const RAPPEL_ACCES: u64 = 14 * 86400;

fn s(t: impl AsRef<str>) -> SharedString {
    SharedString::from(t.as_ref())
}

fn liste(v: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(s).collect::<Vec<_>>()))
}

// ----- Fenêtre principale -----

struct Cache {
    etat: Option<c::EtatApp>,
    appareils: Vec<crate::Appareil>,
    qr_svg: String,
    qr: Image,
}

pub struct Interface {
    pub fenetre: crate::FenetrePrincipale,
    cache: Rc<RefCell<Cache>>,
    _minuterie: slint::Timer,
}

impl Interface {
    pub fn nouvelle(moteur: Rc<dyn Moteur>) -> Result<Self, slint::PlatformError> {
        let f = crate::FenetrePrincipale::new()?;
        crate::peinture::installer(f.global::<crate::Palette>());
        let cache = Rc::new(RefCell::new(Cache {
            etat: None,
            appareils: Vec::new(),
            qr_svg: String::new(),
            qr: Image::default(),
        }));
        f.on_engrenage(engrenage);
        f.global::<crate::SaisieLicence>().on_verifier(format_code);
        brancher(&f, moteur, cache.clone());
        // Chaque seconde : compte à rebours, « Il y a 3 jours » après minuit, échéance de l'accès
        let minuterie = slint::Timer::default();
        {
            let faible = f.as_weak();
            let cache = cache.clone();
            minuterie.start(
                slint::TimerMode::Repeated,
                Duration::from_secs(1),
                move || {
                    let Some(f) = faible.upgrade() else { return };
                    let etat = cache.borrow().etat.clone();
                    if let Some(e) = etat {
                        appliquer(&f, &cache, &e);
                    }
                },
            );
        }
        Ok(Self {
            fenetre: f,
            cache,
            _minuterie: minuterie,
        })
    }

    /// Nouvel état publié par le moteur
    pub fn appliquer(&self, etat: &c::EtatApp) {
        if (etat.maj.etat == c::EtatMaj::Installation
            || (etat.maj.obligatoire
                && self.fenetre.get_confirmation() != crate::Confirmation::Quitter))
            && self.fenetre.get_confirmation() != crate::Confirmation::Rapport
        {
            self.fenetre.set_confirmation(crate::Confirmation::Aucune);
            self.fenetre.set_sortie_en_cours(false);
        }
        if etat.pc != c::EtatPc::Session {
            self.fenetre.set_fermeture(false);
        }
        self.cache.borrow_mut().etat = Some(etat.clone());
        appliquer(&self.fenetre, &self.cache, etat);
    }

    pub fn bref(&self, b: &c::Bref) {
        if matches!(
            b,
            c::Bref::FinImpossible | c::Bref::ServiceOccupe | c::Bref::ServiceIndisponible
        ) {
            self.fenetre.set_fermeture(false);
            if self.fenetre.get_sortie_en_cours() {
                self.fenetre.set_sortie_en_cours(false);
                self.fenetre.set_sortie_impossible(true);
                return;
            }
        }
        if matches!(
            b,
            c::Bref::Repare
                | c::Bref::AucuneReparation
                | c::Bref::RedemarrageDemande
                | c::Bref::ReparationImpossible
                | c::Bref::MaintenanceIndisponible
                | c::Bref::ServiceOccupe
                | c::Bref::ServiceIndisponible
        ) {
            self.fenetre.set_verification(false);
        }
        let texte = match b {
            c::Bref::RapportEnvoye => "Rapport enregistré".to_string(),
            c::Bref::RapportImpossible => {
                "Rapport non enregistré. Vérifiez l’espace disponible.".to_string()
            }
            c::Bref::AccesImpossible => {
                "Accès partout indisponible. Vérifiez la connexion Internet.".to_string()
            }
            c::Bref::IconeIndisponible => "Icône de notification indisponible".to_string(),
            c::Bref::ServiceOccupe => "Service occupé. Réessayez dans un instant.".to_string(),
            c::Bref::ServiceIndisponible => {
                "Le service ne répond pas. Relancez Accio PC.".to_string()
            }
            c::Bref::MaintenanceIndisponible => {
                "Pour réparer Accio PC, ouvrez le dernier installateur.".to_string()
            }
            c::Bref::Repare => "Réparation terminée".to_string(),
            c::Bref::RedemarrageDemande => "Redémarrage des connexions demandé".to_string(),
            c::Bref::AucuneReparation => "Aucune réparation nécessaire".to_string(),
            c::Bref::ReparationImpossible => {
                "Réparation incomplète. Réessayez hors session ou ouvrez le dernier installateur."
                    .to_string()
            }
            c::Bref::FinImpossible => {
                "Fermeture non confirmée. Vérifiez la session sur l’appareil.".to_string()
            }
            c::Bref::Reinitialise => "Réglages réinitialisés".to_string(),
            c::Bref::ReinitialisationIncomplete => "Réinitialisation incomplète".to_string(),
            c::Bref::AppareilRetire(nom) => format!("{nom} retiré"),
            c::Bref::MajImpossible => {
                "Mise à jour interrompue. Réessayez dans Réglages.".to_string()
            }
            c::Bref::LicenceImpossible => {
                "Activation indisponible. Réessayez dans un instant.".to_string()
            }
            c::Bref::ReglageImpossible => {
                "Réglage non appliqué. Réessayez dans un instant.".to_string()
            }
            c::Bref::ImageEnregistree => "L’image changera à la prochaine connexion.".to_string(),
        };
        self.fenetre.set_bref(s(texte));
    }

    pub fn ouvrir_page(&self, p: c::Page) {
        self.fenetre.invoke_aller(page(p));
    }
}

// Slint 1.16 en rendu logiciel ne transforme pas les chemins. La roue est
// construite dans la grille des icônes, seulement pendant les 300 ms du geste.
fn engrenage(tour: f32) -> slint::SharedString {
    use std::fmt::Write;
    let mut trace = String::with_capacity(640);
    for dent in 0..8 {
        for (angle, rayon) in [(-16., 8.), (-8., 10.5), (8., 10.5), (16., 8.)] {
            let (sin, cos) = (tour * 135. + dent as f32 * 45. + angle)
                .to_radians()
                .sin_cos();
            let instruction = if trace.is_empty() { 'M' } else { 'L' };
            let _ = write!(
                trace,
                "{instruction}{:.2} {:.2}",
                12. + rayon * cos,
                12. + rayon * sin
            );
        }
    }
    trace.push_str("ZM15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12Z");
    trace.into()
}

fn page(p: c::Page) -> crate::Page {
    match p {
        c::Page::Accueil => crate::Page::Accueil,
        c::Page::Association => crate::Page::Association,
        c::Page::Reglages => crate::Page::Reglages,
        c::Page::Acces => crate::Page::Acces,
        c::Page::Licences => crate::Page::Licences,
    }
}

fn brancher(f: &crate::FenetrePrincipale, m: Rc<dyn Moteur>, cache: Rc<RefCell<Cache>>) {
    let envoi = move |c: Commande| {
        let autorisee = cache
            .borrow()
            .etat
            .as_ref()
            .is_some_and(|etat| etat.autorise(&c));
        if autorisee {
            m.commande(c);
        }
    };
    let e = Rc::new(envoi);
    macro_rules! simple {
        ($rappel:ident, $commande:expr) => {{
            let e = e.clone();
            f.$rappel(move || e($commande));
        }};
    }
    {
        let e = e.clone();
        f.on_page_changee(move |p| {
            e(Commande::PageOuverte(match p {
                crate::Page::Accueil => c::Page::Accueil,
                crate::Page::Association => c::Page::Association,
                crate::Page::Reglages => c::Page::Reglages,
                crate::Page::Acces => c::Page::Acces,
                crate::Page::Licences => c::Page::Licences,
            }))
        });
    }
    {
        let e = e.clone();
        f.on_activer_licence(move |code| {
            e(Commande::ActiverLicence(c::CodeLicence(code.to_string())))
        });
    }
    simple!(on_nouveau_code, Commande::NouveauCode);
    simple!(on_terminer_session, Commande::TerminerSession);
    {
        let e = e.clone();
        f.on_quitter(move |en_session, appareil| {
            e(Commande::Quitter {
                en_session,
                appareil: appareil.into(),
            });
        });
    }
    simple!(on_reprendre, Commande::Reprendre);
    simple!(on_reparer, Commande::Reparer);
    simple!(on_envoyer_rapport, Commande::EnvoyerRapport);
    simple!(on_activer_acces, Commande::ActiverAcces);
    simple!(on_prolonger_acces, Commande::ProlongerAcces);
    simple!(on_deconnecter_acces, Commande::DeconnecterAcces);
    simple!(on_rechercher_maj, Commande::RechercherMaj);
    simple!(on_installer_maj, Commande::InstallerMaj);
    {
        let e = e.clone();
        f.on_reinitialiser(move |garder| e(Commande::Reinitialiser { garder }));
    }
    simple!(on_desinstaller, Commande::Desinstaller);
    {
        let e = e.clone();
        f.on_renommer_pc(move |nom| e(Commande::RenommerPc(nom.trim().to_string())));
    }
    {
        let e = e.clone();
        f.on_renommer_appareil(move |id, nom| {
            e(Commande::RenommerAppareil {
                id: id.to_string(),
                nom: nom.trim().to_string(),
            })
        });
    }
    {
        let e = e.clone();
        f.on_retirer_appareil(move |id| e(Commande::RetirerAppareil { id: id.to_string() }));
    }
    {
        let e = e.clone();
        f.on_reglage_bool(move |r, v| {
            let m = match r {
                crate::Reglage::DemarrerAvecWindows => c::ReglageModifie::DemarrerAvecWindows(v),
                crate::Reglage::IconeNotification => c::ReglageModifie::IconeNotification(v),
                crate::Reglage::MajAuto => c::ReglageModifie::MajAuto(v),
                crate::Reglage::Protection => c::ReglageModifie::Protection(v),
                _ => return,
            };
            e(Commande::Reglage(m));
        });
    }
    {
        let e = e.clone();
        let faible = f.as_weak();
        f.on_reglage_choix(move |r, i| {
            let i = i.max(0) as usize;
            let m = match r {
                crate::Reglage::Apparence => {
                    let a = [
                        c::Apparence::Systeme,
                        c::Apparence::Sombre,
                        c::Apparence::Clair,
                    ][i.min(2)];
                    // Tout de suite, sans attendre le moteur
                    if let Some(f) = faible.upgrade() {
                        systeme::appliquer_apparence(&f.global::<crate::Palette>(), a);
                        systeme::habiller(f.window(), a, false);
                    }
                    c::ReglageModifie::Apparence(a)
                }
                crate::Reglage::Ecran => c::ReglageModifie::Ecran(i),
                crate::Reglage::Qualite => c::ReglageModifie::Qualite(i),
                _ => return,
            };
            e(Commande::Reglage(m));
        });
    }
}

fn format_code(texte: SharedString) -> crate::FormatCode {
    use accio_pc_protocole::licence::{Erreur, LONGUEUR, lire};
    let (complet, compteur, erreur) = match lire(&texte) {
        Ok(_) => (true, format!("{LONGUEUR} / {LONGUEUR}"), ""),
        Err(Erreur::Incomplet(n)) => (false, format!("{n} / {LONGUEUR}"), ""),
        Err(Erreur::Caractere) => (
            false,
            String::new(),
            "Utilisez les lettres de A à Z et les chiffres de 2 à 7.",
        ),
        Err(Erreur::TropLong) => (false, String::new(), "Le code dépasse 26 caractères."),
    };
    crate::FormatCode {
        complet,
        compteur: compteur.into(),
        erreur: erreur.into(),
    }
}

fn appliquer(f: &crate::FenetrePrincipale, cache: &Rc<RefCell<Cache>>, e: &c::EtatApp) {
    let maintenant = horloge::maintenant();
    let ici = horloge::locale(maintenant);

    f.set_numero_poste(s(e
        .licence
        .poste
        .map(|n| n.to_string())
        .unwrap_or_default()));
    f.set_etat_licence(s(&e.licence.etat));
    f.set_activation_requise(e.licence.bloquee());
    let echeance = |secondes: Option<u64>| {
        secondes
            .map(|t| {
                let d = horloge::locale(t);
                s(format!(
                    "{} à {:02}:{:02}",
                    textes::date_longue(d),
                    d.heure,
                    d.minute
                ))
            })
            .unwrap_or_default()
    };
    f.set_fin_licence(echeance(e.licence.fin));
    f.set_limite_hors_ligne(echeance(e.licence.limite_hors_ligne));
    f.set_pc(crate::VuePc {
        etat: match e.pc {
            c::EtatPc::Demarrage => crate::EtatPc::Demarrage,
            c::EtatPc::Pret => crate::EtatPc::Pret,
            c::EtatPc::Session => crate::EtatPc::Session,
            c::EtatPc::Pause => crate::EtatPc::Pause,
            c::EtatPc::Indisponible => crate::EtatPc::Indisponible,
            c::EtatPc::Reparation => crate::EtatPc::Reparation,
            c::EtatPc::EchecReparation => crate::EtatPc::EchecReparation,
            c::EtatPc::HorsLigne => crate::EtatPc::HorsLigne,
        },
        nom: s(&e.nom_pc),
        session: s(e.session.as_deref().unwrap_or_default()),
    });

    let appareils: Vec<crate::Appareil> = e
        .appareils
        .iter()
        .map(|a| crate::Appareil {
            id: s(&a.id),
            nom: s(&a.nom),
            r#type: if a.tablette {
                crate::TypeAppareil::Tablette
            } else {
                crate::TypeAppareil::Telephone
            },
            etat: if a.appli_trop_ancienne {
                crate::EtatAppareil::TropAncien
            } else {
                match a.connexion {
                    c::Connexion::Connecte => crate::EtatAppareil::Connecte,
                    c::Connexion::Session => crate::EtatAppareil::Session,
                    c::Connexion::Vu(_) => crate::EtatAppareil::Absent,
                    c::Connexion::Jamais => crate::EtatAppareil::Jamais,
                }
            },
            vu: match a.connexion {
                c::Connexion::Vu(t) => s(textes::derniere_connexion(horloge::locale(t), ici)),
                _ => SharedString::new(),
            },
        })
        .collect();
    {
        let mut k = cache.borrow_mut();
        if k.appareils != appareils {
            // Le dialogue a été ouvert sur un appareil précis. Une déconnexion peut
            // réordonner la liste pendant que l’utilisateur confirme le retrait.
            if matches!(
                f.get_confirmation(),
                crate::Confirmation::Retirer | crate::Confirmation::RenommerAppareil
            ) && let Ok(i) = usize::try_from(f.get_cible())
                && k.appareils.get(i).map(|p| &p.id) != appareils.get(i).map(|p| &p.id)
            {
                f.set_confirmation(crate::Confirmation::Aucune);
                f.set_cible(-1);
            }
            f.set_appareils(ModelRc::new(VecModel::from(appareils.clone())));
            k.appareils = appareils;
        }
    }

    f.set_acces(match &e.acces {
        c::Acces::Desactive => crate::VueAcces {
            etat: crate::EtatAcces::Desactive,
            ..Default::default()
        },
        c::Acces::Connexion => crate::VueAcces {
            etat: crate::EtatAcces::Connexion,
            ..Default::default()
        },
        c::Acces::Actif { compte, echeance }
        | c::Acces::SansInternet { compte, echeance }
        | c::Acces::AReconnecter { compte, echeance } => {
            let etat = match &e.acces {
                c::Acces::SansInternet { .. } => crate::EtatAcces::SansInternet,
                c::Acces::AReconnecter { .. } => crate::EtatAcces::AReconnecter,
                _ if *echeance == 0 => crate::EtatAcces::Actif,
                _ if *echeance <= maintenant => crate::EtatAcces::Expire,
                _ if *echeance - maintenant <= RAPPEL_ACCES => crate::EtatAcces::Bientot,
                _ => crate::EtatAcces::Actif,
            };
            let d = horloge::locale(*echeance);
            crate::VueAcces {
                etat,
                echeance: if *echeance == 0 {
                    SharedString::new()
                } else {
                    s(textes::date_longue(d))
                },
                echeance_courte: s(textes::date_courte(d)),
                compte: s(compte),
            }
        }
    });

    if let Some(a) = &e.association {
        let qr = {
            let mut k = cache.borrow_mut();
            if a.qr_svg.is_empty() || a.expire_a <= maintenant {
                k.qr_svg.clear();
                k.qr = Image::default();
            } else if k.qr_svg != a.qr_svg {
                k.qr = Image::load_from_svg_data(a.qr_svg.as_bytes()).unwrap_or_default();
                k.qr_svg = a.qr_svg.clone();
            }
            k.qr.clone()
        };
        let mut etape = match a.etape {
            c::EtapeAssociation::Preparation => crate::EtapeAssociation::Preparation,
            c::EtapeAssociation::Attente => crate::EtapeAssociation::Attente,
            c::EtapeAssociation::Connexion => crate::EtapeAssociation::Connexion,
            c::EtapeAssociation::Reussie => crate::EtapeAssociation::Reussie,
            c::EtapeAssociation::Expiree => crate::EtapeAssociation::Expiree,
            c::EtapeAssociation::Bloquee => crate::EtapeAssociation::Bloquee,
            c::EtapeAssociation::TropAncienne => crate::EtapeAssociation::TropAncienne,
            c::EtapeAssociation::Impossible => crate::EtapeAssociation::Impossible,
        };
        // Le compte à rebours arrive à zéro avant la confirmation du moteur : même écran tout de suite
        if etape == crate::EtapeAssociation::Attente && a.expire_a <= maintenant {
            etape = crate::EtapeAssociation::Expiree;
        }
        f.set_association(crate::VueAssociation {
            etape,
            qr,
            code: if etape == crate::EtapeAssociation::Attente {
                s(textes::code_manuel(&a.code))
            } else {
                SharedString::new()
            },
            restant: s(textes::restant(a.expire_a.saturating_sub(maintenant))),
            appareil: s(&a.appareil),
            attente: s(textes::attente(
                a.nouvel_essai_a.saturating_sub(maintenant).max(1),
            )),
        });
    } else {
        let mut k = cache.borrow_mut();
        k.qr_svg.clear();
        k.qr = Image::default();
        drop(k);
        f.set_association(crate::VueAssociation {
            etape: crate::EtapeAssociation::Preparation,
            ..Default::default()
        });
    }

    f.set_maj(crate::VueMaj {
        etat: match e.maj.etat {
            c::EtatMaj::AJour => crate::EtatMaj::AJour,
            c::EtatMaj::Recherche => crate::EtatMaj::Recherche,
            c::EtatMaj::Disponible if e.pc == c::EtatPc::Session || e.session.is_some() => {
                crate::EtatMaj::ApresSession
            }
            c::EtatMaj::Disponible => crate::EtatMaj::Disponible,
            c::EtatMaj::Telechargement => crate::EtatMaj::Telechargement,
            c::EtatMaj::Installation => crate::EtatMaj::Installation,
            c::EtatMaj::ApresSession => crate::EtatMaj::ApresSession,
            c::EtatMaj::Erreur => crate::EtatMaj::Erreur,
            c::EtatMaj::HorsLigne => crate::EtatMaj::HorsLigne,
        },
        version: s(&e.maj.version),
        nouvelle: s(e.maj.nouvelle.as_deref().unwrap_or_default()),
        progression: e.maj.progression,
        obligatoire: e.maj.obligatoire,
    });

    let r = &e.reglages;
    let actuels = f.get_reglages();
    let options_changees = actuels
        .ecran_options
        .iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        != r.ecran.options
        || actuels
            .qualite_options
            .iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            != r.qualite.options;
    f.set_reglages(crate::VueReglages {
        demarrer_avec_windows: r.demarrer_avec_windows,
        icone_notification: r.icone_notification,
        apparence: match r.apparence {
            c::Apparence::Systeme => 0,
            c::Apparence::Sombre => 1,
            c::Apparence::Clair => 2,
        },
        ecran_options: if options_changees {
            liste(&r.ecran.options)
        } else {
            actuels.ecran_options
        },
        ecran: r.ecran.index as i32,
        qualite_options: if options_changees {
            liste(&r.qualite.options)
        } else {
            actuels.qualite_options
        },
        qualite: r.qualite.index as i32,
        maj_auto: r.maj_auto,
        protection: r.protection == Some(true),
        politique_disponible: r.protection.is_some(),
        motif_politique: r.motif_protection.as_str().into(),
    });
    systeme::appliquer_apparence(&f.global::<crate::Palette>(), r.apparence);
}

// ----- Installateur -----

pub struct InterfaceInstallation {
    pub fenetre: crate::FenetreInstallateur,
    etat: Rc<RefCell<Option<c::EtatInstallation>>>,
}

impl InterfaceInstallation {
    pub fn nouvelle(moteur: Rc<dyn MoteurInstallation>) -> Result<Self, slint::PlatformError> {
        let f = crate::FenetreInstallateur::new()?;
        crate::peinture::installer(f.global::<crate::Palette>());
        let etat: Rc<RefCell<Option<c::EtatInstallation>>> = Rc::new(RefCell::new(None));
        {
            let moteur = moteur.clone();
            let faible = f.as_weak();
            f.on_action(move |a| {
                let garder = faible
                    .upgrade()
                    .map(|f| f.get_garder_appareils())
                    .unwrap_or(true);
                let a = match a {
                    crate::ActionInstallation::AccepterCertificat => {
                        c::ActionInstallation::AccepterCertificat
                    }
                    crate::ActionInstallation::AvecPolitique => {
                        c::ActionInstallation::Politique(true)
                    }
                    crate::ActionInstallation::SansPolitique => {
                        c::ActionInstallation::Politique(false)
                    }
                    crate::ActionInstallation::Installer => c::ActionInstallation::Lancer,
                    crate::ActionInstallation::Reessayer => c::ActionInstallation::Reessayer,
                    crate::ActionInstallation::Annuler => c::ActionInstallation::Annuler,
                    crate::ActionInstallation::Fermer => c::ActionInstallation::Fermer,
                    crate::ActionInstallation::EnvoyerRapport => {
                        c::ActionInstallation::EnvoyerRapport
                    }
                    crate::ActionInstallation::Redemarrer => c::ActionInstallation::Redemarrer,
                    crate::ActionInstallation::PlusTard => c::ActionInstallation::PlusTard,
                    crate::ActionInstallation::Ouvrir => c::ActionInstallation::Ouvrir,
                    crate::ActionInstallation::Reparer => c::ActionInstallation::Reparer,
                    crate::ActionInstallation::Associer => c::ActionInstallation::Associer,
                    crate::ActionInstallation::Desinstaller => {
                        c::ActionInstallation::Desinstaller {
                            garder_appareils: garder,
                        }
                    }
                    crate::ActionInstallation::Aucune => return,
                };
                moteur.action(a);
            });
        }
        {
            // Fermer la fenêtre : jamais pendant l'écriture des pilotes ; sinon comme Annuler ou Fermer
            let etat = etat.clone();
            let moteur = moteur.clone();
            f.window().on_close_requested(move || {
                let e = etat.borrow().clone();
                match e {
                    Some(e)
                        if e.ecran == c::EcranInstallation::AttenteAccord
                            || (e.ecran == c::EcranInstallation::Progression && !e.annulable) =>
                    {
                        slint::CloseRequestResponse::KeepWindowShown
                    }
                    Some(e)
                        if matches!(
                            e.ecran,
                            c::EcranInstallation::Progression | c::EcranInstallation::Annulation
                        ) =>
                    {
                        moteur.action(c::ActionInstallation::Annuler);
                        slint::CloseRequestResponse::KeepWindowShown
                    }
                    _ => {
                        moteur.action(c::ActionInstallation::Fermer);
                        slint::CloseRequestResponse::HideWindow
                    }
                }
            });
        }
        Ok(Self { fenetre: f, etat })
    }

    pub fn appliquer(&self, e: &c::EtatInstallation) {
        *self.etat.borrow_mut() = Some(e.clone());
        self.fenetre.set_vue(vue_installation(e));
    }
}

pub fn vue_installation(e: &c::EtatInstallation) -> crate::VueInstallation {
    use crate::ActionInstallation as A;
    let bouton = |b: BoutonProbleme| match b {
        BoutonProbleme::Aucun => A::Aucune,
        BoutonProbleme::Fermer => A::Fermer,
        BoutonProbleme::Reessayer => A::Reessayer,
        BoutonProbleme::EnvoyerRapport => A::EnvoyerRapport,
        BoutonProbleme::Redemarrer => A::Redemarrer,
        BoutonProbleme::Ouvrir => A::Ouvrir,
    };
    let mut v = crate::VueInstallation {
        mode: match e.mode {
            c::ModeInstallation::Installation => crate::ModeInstallation::Installation,
            c::ModeInstallation::MiseAJour => crate::ModeInstallation::MiseAJour,
            c::ModeInstallation::Reparation => crate::ModeInstallation::Reparation,
            c::ModeInstallation::Desinstallation => crate::ModeInstallation::Desinstallation,
        },
        taille: if e.taille > 0 {
            s(textes::taille(e.taille))
        } else {
            SharedString::new()
        },
        etape: s(textes::etape(e.etape)),
        progression: e.progression,
        annulable: e.annulable,
        session: s(e.session.as_deref().unwrap_or_default()),
        proposer_association: e.proposer_association,
        avec_activation: e.avec_activation,
        activation_requise: e.activation_requise,
        rapport_envoye: e.rapport_envoye,
        redemarrage_requis: e.redemarrage_requis,
        ..Default::default()
    };
    v.ecran = match &e.ecran {
        c::EcranInstallation::AccordPolitique => crate::EcranInstallation::AccordPolitique,
        c::EcranInstallation::AccordCertificat => crate::EcranInstallation::AccordCertificat,
        c::EcranInstallation::AttenteSession => crate::EcranInstallation::AttenteSession,
        c::EcranInstallation::Reprise => crate::EcranInstallation::Reprise,
        c::EcranInstallation::Verification => crate::EcranInstallation::Verification,
        c::EcranInstallation::Bienvenue => crate::EcranInstallation::Bienvenue,
        c::EcranInstallation::AttenteAccord => crate::EcranInstallation::AttenteAccord,
        c::EcranInstallation::AccordRefuse => crate::EcranInstallation::AccordRefuse,
        c::EcranInstallation::Progression => crate::EcranInstallation::Progression,
        c::EcranInstallation::Annulation => crate::EcranInstallation::Annulation,
        c::EcranInstallation::Termine => crate::EcranInstallation::Termine,
        c::EcranInstallation::Redemarrage => crate::EcranInstallation::Redemarrage,
        c::EcranInstallation::DejaInstalle => crate::EcranInstallation::DejaInstalle,
        c::EcranInstallation::AutreInstallation => crate::EcranInstallation::AutreInstallation,
        c::EcranInstallation::ConfirmerDesinstallation => {
            crate::EcranInstallation::ConfirmerDesinstallation
        }
        c::EcranInstallation::Desinstalle => crate::EcranInstallation::Desinstalle,
        c::EcranInstallation::Probleme(p) => {
            if let c::Probleme::EspaceInsuffisant {
                necessaire,
                disponible,
                ..
            } = p
            {
                v.disque = true;
                v.progression = (*disponible as f32 / (*necessaire).max(1) as f32).min(1.0);
            }
            v.mode_s = matches!(p, c::Probleme::ModeS);
            let t = textes::probleme(p, e.mode);
            v.titre = s(t.titre);
            v.texte = s(t.texte);
            v.code = s(t.code);
            v.action1 = bouton(t.boutons[0]);
            v.action2 = bouton(t.boutons[1]);
            crate::EcranInstallation::Message
        }
    };
    v
}
