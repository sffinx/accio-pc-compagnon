//! L'assistant reste sous le compte interactif. Les deux flux sont des tubes hérités
//! du lanceur, jamais des fichiers de commande dans le profil.
use crate::contrat::{
    ActionInstallation as Action, Apparence, EcranInstallation as Ecran, Etape,
    EtatInstallation as Etat, ModeInstallation as Mode, MoteurInstallation, Probleme,
};
use crate::liaison::InterfaceInstallation;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

struct Assistant {
    interface: RefCell<Weak<InterfaceInstallation>>,
    etat: RefCell<Etat>,
    proposer_politique: bool,
}

impl Assistant {
    fn afficher(&self) {
        if let Some(ui) = self.interface.borrow().upgrade() {
            ui.appliquer(&self.etat.borrow());
        }
    }

    fn publier(&self, message: &str) {
        let mut sortie = std::io::stdout().lock();
        if writeln!(sortie, "{message}")
            .and_then(|_| sortie.flush())
            .is_err()
        {
            self.recevoir("interrompu");
        }
    }

    fn recevoir(&self, message: &str) {
        let mut e = self.etat.borrow_mut();
        let retrait = e.mode == Mode::Desinstallation;
        e.ecran = match message {
            "refus" => Ecran::AccordRefuse,
            "reprise-garder" if retrait => {
                if let Some(ui) = self.interface.borrow().upgrade() {
                    ui.fenetre.set_garder_appareils(true);
                }
                Ecran::Reprise
            }
            "reprise" => Ecran::Reprise,
            "autorisation" => Ecran::AttenteAccord,
            "socle" | "profil" => {
                let profil = message == "profil";
                e.progression = if profil { 0.8 } else { 0.1 };
                e.etape = match (retrait, profil) {
                    (true, false) => Etape::Arret,
                    (true, true) => Etape::Nettoyage,
                    (false, true) => Etape::Demarrage,
                    (false, false) => Etape::Preparation,
                };
                Ecran::Progression
            }
            "activation" if !retrait => {
                e.activation_requise = true;
                Ecran::Termine
            }
            "premier-appareil" if e.mode == Mode::Installation => {
                e.proposer_association = true;
                Ecran::Termine
            }
            "termine" => {
                if retrait {
                    Ecran::Desinstalle
                } else {
                    Ecran::Termine
                }
            }
            "redemarrage" => Ecran::Redemarrage,
            "session" => Ecran::AttenteSession,
            "paquet" => Ecran::Probleme(Probleme::FichierAbime),
            "pilote-refuse" => Ecran::Probleme(Probleme::PiloteRefuse{code:Some("0xC0000428".into())}),
            "maintenance" => Ecran::Probleme(Probleme::Operation {
                message: "Accio PC effectue déjà une opération de maintenance. Attendez la fin de cette opération, puis réessayez.".into(),
            }),
            "interrompu" => Ecran::Probleme(Probleme::Interrompue{code:None}),
            v if v.starts_with("echec-") => Ecran::Probleme(Probleme::Interrompue{
                code:v.strip_prefix("echec-").filter(|s|s.len()==8 && s.bytes().all(|b|b.is_ascii_hexdigit())).map(|s|format!("0x{s}"))
            }),
            "version" => Ecran::Probleme(Probleme::VersionPlusRecente),
            "processeur" => Ecran::Probleme(Probleme::Processeur),
            "mode-s" => Ecran::Probleme(Probleme::ModeS),
            "redemarrage-windows" => Ecran::Probleme(Probleme::RedemarrageEnAttente),
            v if v.starts_with("disque ") => {
                let mut mots=v.split_whitespace().skip(1);
                if let (Some(lecteur),Some(disponible))=(mots.next(),mots.next().and_then(|n|n.parse::<u64>().ok())) {
                    Ecran::Probleme(Probleme::EspaceInsuffisant{lecteur:lecteur.into(),necessaire:e.taille,disponible})
                }else{Ecran::Probleme(Probleme::Interrompue{code:None})}
            }
            "profil-incomplet" => Ecran::Probleme(Probleme::ProfilIncomplet),
            "profil-incompatible" => Ecran::Probleme(Probleme::Operation {
                message: "Le profil existant est incomplet. Restaurez sa sauvegarde avant de réessayer. Vos données sont conservées.".into(),
            }),
            _ => Ecran::Probleme(Probleme::Operation {
                message: "Accio PC n’a pas pu terminer l’opération. Relancez l’installation.".into(),
            }),
        };
        drop(e);
        self.afficher();
    }
}

fn choisir(etat: &mut Etat, action: Action, politique: bool) -> Option<&'static str> {
    let retrait = etat.mode == Mode::Desinstallation;
    if etat.session.is_some()
        && matches!(
            action,
            Action::Lancer | Action::Reparer | Action::Desinstaller { .. } | Action::Redemarrer
        )
    {
        return None;
    }
    let message = match (&etat.ecran, action) {
        (Ecran::Progression | Ecran::AttenteAccord, _) => return None,
        (_, Action::Fermer | Action::Annuler | Action::PlusTard) => return Some("fermer"),
        (Ecran::Redemarrage, Action::Redemarrer) => return Some("redemarrer"),
        (Ecran::Probleme(Probleme::RedemarrageEnAttente), Action::Redemarrer) => {
            return Some("redemarrer");
        }
        (Ecran::Probleme(Probleme::EspaceInsuffisant { .. }), Action::Reessayer) => {
            etat.ecran = Ecran::Verification;
            return Some("verifier-disque");
        }
        (Ecran::Termine | Ecran::DejaInstalle, Action::Ouvrir) => return Some("ouvrir"),
        (Ecran::Probleme(Probleme::VersionPlusRecente), Action::Ouvrir) if !retrait => {
            return Some("ouvrir");
        }
        (Ecran::Probleme(Probleme::VersionPlusRecente), _) => return None,
        (Ecran::Termine, Action::Associer)
            if etat.proposer_association && !etat.activation_requise =>
        {
            return Some("associer");
        }
        (Ecran::Probleme(Probleme::ProfilIncomplet), Action::Reessayer) => {
            etat.ecran = Ecran::Progression;
            return Some("reprendre-profil");
        }
        (Ecran::ConfirmerDesinstallation, Action::Desinstaller { garder_appareils }) if retrait => {
            if garder_appareils {
                "retirer"
            } else {
                "effacer"
            }
        }
        (Ecran::Bienvenue | Ecran::DejaInstalle, Action::Lancer | Action::Reparer) if !retrait => {
            etat.ecran = Ecran::AccordCertificat;
            return None;
        }
        (Ecran::AccordCertificat, Action::AccepterCertificat) if !retrait => {
            if politique {
                etat.ecran = Ecran::AccordPolitique;
                return None;
            }
            "installer"
        }
        (Ecran::AccordPolitique, Action::Politique(choix)) if politique && !retrait => {
            if choix {
                "installer-politique"
            } else {
                "installer"
            }
        }
        (
            Ecran::Reprise | Ecran::AttenteSession | Ecran::AccordRefuse | Ecran::Probleme(_),
            Action::Reessayer,
        ) => {
            etat.ecran = if retrait {
                Ecran::ConfirmerDesinstallation
            } else {
                Ecran::Bienvenue
            };
            return None;
        }
        _ => return None,
    };
    etat.ecran = Ecran::AttenteAccord;
    Some(message)
}

impl MoteurInstallation for Assistant {
    fn action(&self, a: Action) {
        let message = choisir(&mut self.etat.borrow_mut(), a, self.proposer_politique);
        self.afficher();
        if let Some(ordre) = message {
            self.publier(ordre);
            if matches!(ordre, "ouvrir" | "associer" | "fermer" | "redemarrer") {
                let _ = slint::quit_event_loop();
            }
        }
    }
}

fn initial(mode: Mode, taille: u64) -> Etat {
    Etat {
        mode,
        ecran: match mode {
            Mode::Desinstallation => Ecran::ConfirmerDesinstallation,
            Mode::Reparation => Ecran::DejaInstalle,
            _ => Ecran::Bienvenue,
        },
        taille,
        etape: Etape::Preparation,
        progression: 0.0,
        annulable: false,
        session: None,
        proposer_association: false,
        avec_activation: option_env!("ACCIO_LICENCE_URL").is_some_and(|url| !url.is_empty()),
        activation_requise: false,
        rapport_envoye: false,
        redemarrage_requis: false,
    }
}

pub fn ouvrir(
    mode: Mode,
    taille: u64,
    politique: bool,
    windows_11: bool,
    plus_recent: bool,
) -> Result<(), String> {
    let mut debut = initial(mode, taille);
    if !windows_11 && mode != Mode::Desinstallation {
        debut.ecran = Ecran::Probleme(Probleme::WindowsTropAncien {
            version: "Windows 10".into(),
        });
    } else if plus_recent {
        debut.ecran = Ecran::Probleme(Probleme::VersionPlusRecente);
    }
    let assistant = Rc::new(Assistant {
        interface: RefCell::new(Weak::new()),
        etat: RefCell::new(debut),
        proposer_politique: politique,
    });
    let ui =
        Rc::new(InterfaceInstallation::nouvelle(assistant.clone()).map_err(|e| e.to_string())?);
    *assistant.interface.borrow_mut() = Rc::downgrade(&ui);
    #[cfg(windows)]
    ui.fenetre.on_parametres({
        let faible=ui.fenetre.as_weak();
        move |disque|{
            let chemin=if disque {"ms-settings:storagesense"}else{"ms-settings:activation"};
            if crate::bureau::ouvrir_destination(chemin).is_err() && let Some(f)=faible.upgrade() {
                let mut vue=f.get_vue();
                vue.texte="Windows n’a pas pu ouvrir les paramètres. Ouvrez Paramètres, puis Système pour vérifier le stockage ou l’activation.".into();
                f.set_vue(vue);
            }
        }
    });
    let versions: Vec<_> = std::env::args().skip(5).collect();
    if let [version, installee] = versions.as_slice()
        && [version, installee]
            .iter()
            .all(|v| v.len() <= 32 && v.split('.').all(|s| s.parse::<u32>().is_ok()))
    {
        ui.fenetre.set_versions(
            format!("Version installée : {installee}\nVersion de l’installateur : {version}")
                .into(),
        );
    }
    ui.fenetre
        .set_texte_licences(include_str!("../../LICENSE").into());
    assistant.afficher();
    #[cfg(windows)]
    let diagnostics = crate::rapports::Suivi::ouvrir(&ui.fenetre, |_| true);
    #[cfg(windows)]
    if let Ok(d) = &diagnostics {
        d.installation(&assistant.etat.borrow());
    }
    let (envoi, reception) = mpsc::sync_channel(8);
    #[cfg(windows)]
    let sessions = {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            loop {
                let resultat = crate::bureau::session_installation();
                let indisponible = resultat.is_err();
                if tx.send(resultat).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(if indisponible { 5 } else { 2 }));
            }
        });
        rx
    };
    std::thread::spawn(move || {
        for ligne in std::io::stdin().lock().lines().map_while(Result::ok) {
            // Le canal du service n’est jamais consulté depuis le fil graphique.
            #[cfg(windows)]
            let ligne = if ligne == "termine" && mode != Mode::Desinstallation {
                String::from(crate::bureau::fin_installation(mode == Mode::Installation))
            } else {
                ligne
            };
            if ligne.len() > 64 || envoi.send(ligne).is_err() {
                break;
            }
        }
        let _ = envoi.send("fin".to_string());
    });
    let suivi = slint::Timer::default();
    suivi.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            #[cfg(windows)]
            if let Ok(Ok(session)) = sessions.try_recv() {
                let mut e = assistant.etat.borrow_mut();
                if e.session != session {
                    e.session = session;
                    if e.session.is_none() && e.ecran == Ecran::AttenteSession {
                        e.ecran = initial(e.mode, e.taille).ecran;
                    }
                    drop(e);
                    assistant.afficher();
                }
            }
            while let Ok(message) = reception.try_recv() {
                if message == "disque-ok" {
                    let mut e = assistant.etat.borrow_mut();
                    if e.ecran == Ecran::Verification {
                        e.ecran = initial(e.mode, e.taille).ecran;
                    }
                    drop(e);
                    assistant.afficher();
                    continue;
                }
                if message == "fin" {
                    let _ = slint::quit_event_loop();
                    return;
                }
                assistant.recevoir(&message);
                #[cfg(windows)]
                if let Ok(d) = &diagnostics {
                    d.installation(&assistant.etat.borrow());
                }
            }
        },
    );
    crate::systeme::placer(ui.fenetre.window(), true);
    ui.fenetre.show().map_err(|e| e.to_string())?;
    let _theme = crate::systeme::suivre_installateur(&ui.fenetre, || Apparence::Sombre);
    slint::run_event_loop().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_active_et_espace_insuffisant_ne_declenchent_pas_lelevation() {
        let mut e = initial(Mode::MiseAJour, 410 * 1024 * 1024);
        e.session = Some("Tablette".into());
        assert_eq!(choisir(&mut e, Action::Lancer, false), None);
        assert_eq!(e.ecran, Ecran::Bienvenue);
        e.session = None;
        e.ecran = Ecran::Probleme(Probleme::EspaceInsuffisant {
            lecteur: "C:".into(),
            necessaire: e.taille,
            disponible: 120 * 1024 * 1024,
        });
        assert_eq!(
            choisir(&mut e, Action::Reessayer, false),
            Some("verifier-disque")
        );
        assert_eq!(e.ecran, Ecran::Verification);
    }
    #[test]
    fn redemarrage_seulement_si_windows_le_demande_et_apres_un_clic() {
        let mut e = initial(Mode::Desinstallation, 0);
        assert_eq!(choisir(&mut e, Action::Redemarrer, false), None);
        e.ecran = Ecran::Redemarrage;
        assert_eq!(choisir(&mut e, Action::PlusTard, false), Some("fermer"));
        assert_eq!(
            choisir(&mut e, Action::Redemarrer, false),
            Some("redemarrer")
        );
    }

    #[test]
    fn bureau_plus_recent_ouvre_sans_reparer_ni_demander_delevation() {
        let mut e = initial(Mode::Reparation, 0);
        e.ecran = Ecran::Probleme(Probleme::VersionPlusRecente);
        for action in [
            Action::Reessayer,
            Action::Reparer,
            Action::AccepterCertificat,
            Action::Lancer,
        ] {
            assert_eq!(choisir(&mut e, action, false), None);
        }
        assert_eq!(choisir(&mut e, Action::Ouvrir, false), Some("ouvrir"));
        assert_eq!(choisir(&mut e, Action::Fermer, false), Some("fermer"));
    }

    #[test]
    fn reinstallation_ne_propose_pas_de_remplacer_une_association() {
        let mut e = initial(Mode::Installation, 1);
        e.ecran = Ecran::Termine;
        assert_eq!(choisir(&mut e, Action::Associer, false), None);
        assert_eq!(choisir(&mut e, Action::Ouvrir, false), Some("ouvrir"));
        e.proposer_association = true;
        e.avec_activation = false;
        assert_eq!(choisir(&mut e, Action::Associer, false), Some("associer"));
        e.avec_activation = true;
        assert_eq!(choisir(&mut e, Action::Associer, false), Some("associer"));
        e.activation_requise = true;
        assert_eq!(choisir(&mut e, Action::Associer, false), None);
        assert_eq!(choisir(&mut e, Action::Ouvrir, false), Some("ouvrir"));
    }

    #[test]
    fn reprise_du_profil_sans_deuxieme_elevation() {
        for mode in [Mode::Installation, Mode::MiseAJour, Mode::Desinstallation] {
            let mut e = initial(mode, 1);
            e.ecran = Ecran::Probleme(Probleme::ProfilIncomplet);
            assert_eq!(
                choisir(&mut e, Action::Reessayer, true),
                Some("reprendre-profil")
            );
            assert_eq!(choisir(&mut e, Action::Reessayer, true), None);
            assert_eq!(e.ecran, Ecran::Progression);
        }
    }

    #[test]
    fn pas_delevation_sans_accord_et_pas_de_double_demande() {
        let mut e = initial(Mode::Installation, 1);
        assert_eq!(choisir(&mut e, Action::Politique(true), true), None);
        assert_eq!(choisir(&mut e, Action::Lancer, true), None);
        assert_eq!(e.ecran, Ecran::AccordCertificat);
        assert_eq!(choisir(&mut e, Action::AccepterCertificat, true), None);
        assert_eq!(e.ecran, Ecran::AccordPolitique);
        assert_eq!(
            choisir(&mut e, Action::Politique(false), true),
            Some("installer")
        );
        assert_eq!(choisir(&mut e, Action::Politique(true), true), None);
        assert_eq!(choisir(&mut e, Action::Fermer, true), None);
    }
    #[test]
    fn reprise_du_retrait_redemande_confirmation_avant_de_toucher_aux_donnees() {
        let mut e = initial(Mode::Desinstallation, 0);
        e.ecran = Ecran::Reprise;
        assert_eq!(
            choisir(
                &mut e,
                Action::Desinstaller {
                    garder_appareils: false
                },
                false
            ),
            None
        );
        assert_eq!(choisir(&mut e, Action::Reessayer, false), None);
        assert_eq!(e.ecran, Ecran::ConfirmerDesinstallation);
        assert_eq!(
            choisir(
                &mut e,
                Action::Desinstaller {
                    garder_appareils: true
                },
                false
            ),
            Some("retirer")
        );
    }

    #[test]
    fn retrait_garde_ou_supprime_sur_confirmation_uniquement() {
        for (garder, ordre) in [(true, "retirer"), (false, "effacer")] {
            let mut e = initial(Mode::Desinstallation, 0);
            assert_eq!(choisir(&mut e, Action::Lancer, false), None);
            assert_eq!(
                choisir(
                    &mut e,
                    Action::Desinstaller {
                        garder_appareils: garder
                    },
                    false
                ),
                Some(ordre)
            );
        }
    }
}
