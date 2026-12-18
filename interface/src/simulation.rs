//! Simulation : tous les états de l'interface (images de contrôle) et un faux moteur qui réagit
//! aux boutons (aperçu interactif). Aucune action réelle sur le PC.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use crate::contrat::*;
use crate::liaison::{Interface, InterfaceInstallation};

/// 14 décembre 2026, 14:30 à Paris : heure figée des images
pub const MAINTENANT: u64 = 1_797_255_000;
const JOUR: u64 = 86_400;
/// 25 mai 2027, midi
const ECHEANCE: u64 = 1_811_246_400;
pub const QR_EXEMPLE: &str = include_str!("../ressources/qr-exemple.svg");
pub const LICENCES_EXEMPLE: &str = "Accio PC\nTous droits réservés.";
const MO: u64 = 1024 * 1024;

pub enum Fenetre {
    Installateur(EtatInstallation),
    Principale(Box<Principale>),
}

pub struct Principale {
    pub etat: EtatApp,
    pub page: crate::Page,
    pub confirmation: crate::Confirmation,
    pub cible: i32,
    pub saisie: String,
    pub bref: Option<Bref>,
}

pub struct Scenario {
    pub nom: &'static str,
    pub clair: bool,
    pub largeur: f32,
    pub hauteur: f32,
    pub fenetre: Fenetre,
}

fn appareil(nom: &str, connexion: Connexion) -> Appareil {
    Appareil {
        id: format!("id-{}", nom.to_lowercase().replace(' ', "-")),
        nom: nom.into(),
        tablette: nom.starts_with("iPad"),
        connexion,
        appli_trop_ancienne: false,
    }
}

fn aujourd_hui_14h02() -> u64 {
    MAINTENANT - 28 * 60
}

pub fn etat_base() -> EtatApp {
    EtatApp {
        licence: Licence::default(),
        mesures_mobile: None,
        pc: EtatPc::Pret,
        nom_pc: "PC du salon".into(),
        session: None,
        appareils: vec![appareil(
            "iPhone 15 Pro Max",
            Connexion::Vu(aujourd_hui_14h02()),
        )],
        acces: Acces::Actif {
            compte: "contact@example.test".into(),
            echeance: ECHEANCE,
        },
        association: None,
        maj: Maj {
            version: "0.1.0".into(),
            etat: EtatMaj::AJour,
            nouvelle: None,
            progression: 0.0,
            obligatoire: false,
        },
        reglages: Reglages {
            demarrer_avec_windows: true,
            icone_notification: true,
            apparence: Apparence::Sombre,
            ecran: Choix {
                options: vec![
                    "À la taille de l'appareil".into(),
                    "Comme l'écran du PC".into(),
                ],
                index: 0,
            },
            qualite: Choix {
                options: vec![
                    "Automatique".into(),
                    "1080p".into(),
                    "1440p".into(),
                    "4K".into(),
                ],
                index: 0,
            },
            maj_auto: true,
            protection: Some(false),
            motif_protection: String::new(),
        },
    }
}

fn association(etape: EtapeAssociation) -> Association {
    Association {
        etape,
        qr_svg: QR_EXEMPLE.into(),
        code: "K7F2-9QXM-4TRD".into(),
        expire_a: MAINTENANT + 272,
        appareil: "iPhone 15 Pro Max".into(),
    }
}

pub fn installation(mode: ModeInstallation, ecran: EcranInstallation) -> EtatInstallation {
    EtatInstallation {
        mode,
        ecran,
        taille: 410 * MO,
        etape: Etape::EcranVirtuel,
        progression: 0.62,
        annulable: false,
        session: None,
        proposer_association: true,
        avec_activation: false,
        activation_requise: false,
        rapport_envoye: false,
        redemarrage_requis: false,
    }
}

/// Tous les états à vérifier, dans l'ordre des parcours
pub fn scenarios() -> Vec<Scenario> {
    use EcranInstallation as E;
    use ModeInstallation as M;
    let mut v = Vec::new();
    let mut inst = |nom, clair, e: EtatInstallation| {
        v.push(Scenario {
            nom,
            clair,
            largeur: 600.0,
            hauteur: 440.0,
            fenetre: Fenetre::Installateur(e),
        })
    };
    let i = installation;
    for (nom, mode, ecran) in [
        ("licence-installation", M::Installation, E::Bienvenue),
        ("licence-fin", M::Installation, E::Termine),
        ("licence-migration", M::MiseAJour, E::Bienvenue),
        ("licence-migration-fin", M::MiseAJour, E::Termine),
    ] {
        inst(
            nom,
            false,
            EtatInstallation {
                avec_activation: true,
                activation_requise: ecran == E::Termine,
                proposer_association: false,
                ..i(mode, ecran)
            },
        );
    }
    inst(
        "i02f-politique",
        false,
        i(M::Installation, E::AccordPolitique),
    );
    inst("i01-bienvenue", false, i(M::Installation, E::Bienvenue));
    inst(
        "i02-bienvenue-clair",
        true,
        i(M::Installation, E::Bienvenue),
    );
    inst(
        "i02b-certificat",
        false,
        i(M::Installation, E::AccordCertificat),
    );
    inst(
        "i02c-certificat-clair",
        true,
        i(M::Installation, E::AccordCertificat),
    );
    inst("i02d-reprise", false, i(M::Reparation, E::Reprise));
    inst(
        "i02e-attente",
        false,
        EtatInstallation {
            session: Some("iPad".into()),
            ..i(M::MiseAJour, E::AttenteSession)
        },
    );
    inst(
        "i03-verification",
        false,
        i(M::Installation, E::Verification),
    );
    inst(
        "i04-attente-accord",
        false,
        i(M::Installation, E::AttenteAccord),
    );
    inst(
        "i05-accord-refuse",
        false,
        i(M::Installation, E::AccordRefuse),
    );
    inst("i06-progression", false, i(M::Installation, E::Progression));
    inst(
        "i07-progression-annulable",
        false,
        EtatInstallation {
            etape: Etape::Preparation,
            progression: 0.08,
            annulable: true,
            ..i(M::Installation, E::Progression)
        },
    );
    inst(
        "i08-progression-clair",
        true,
        EtatInstallation {
            etape: Etape::Reseau,
            progression: 0.81,
            ..i(M::Installation, E::Progression)
        },
    );
    inst("i09-annulation", false, i(M::Installation, E::Annulation));
    inst("i10-termine", false, i(M::Installation, E::Termine));
    inst(
        "i11-termine-reinstallation",
        false,
        EtatInstallation {
            proposer_association: false,
            ..i(M::Installation, E::Termine)
        },
    );
    inst(
        "i12-redemarrage-necessaire",
        false,
        i(M::Installation, E::Redemarrage),
    );
    inst(
        "i13-windows-10",
        true,
        i(
            M::Installation,
            E::Probleme(Probleme::WindowsTropAncien {
                version: "Windows 10".into(),
            }),
        ),
    );
    inst(
        "i14-espace",
        false,
        i(
            M::Installation,
            E::Probleme(Probleme::EspaceInsuffisant {
                lecteur: "C:".into(),
                necessaire: 410 * MO,
                disponible: 120 * MO,
            }),
        ),
    );
    inst(
        "i15-redemarrage-en-attente",
        false,
        i(M::Installation, E::Probleme(Probleme::RedemarrageEnAttente)),
    );
    inst(
        "i16-interrompue",
        false,
        i(
            M::Installation,
            E::Probleme(Probleme::Interrompue {
                code: Some("0x80070005".into()),
            }),
        ),
    );
    inst(
        "i17-rapport-envoye",
        false,
        EtatInstallation {
            rapport_envoye: true,
            ..i(
                M::Installation,
                E::Probleme(Probleme::Interrompue {
                    code: Some("0x80070005".into()),
                }),
            )
        },
    );
    inst(
        "i18-pilote-refuse",
        false,
        i(
            M::Installation,
            E::Probleme(Probleme::PiloteRefuse {
                code: Some("0xC0000428".into()),
            }),
        ),
    );
    inst(
        "i19-processeur",
        false,
        i(M::Installation, E::Probleme(Probleme::Processeur)),
    );
    inst(
        "i20-mode-s",
        false,
        i(M::Installation, E::Probleme(Probleme::ModeS)),
    );
    inst(
        "i21-fichier-abime",
        false,
        i(M::Installation, E::Probleme(Probleme::FichierAbime)),
    );
    inst(
        "i22-version-plus-recente",
        false,
        i(M::Installation, E::Probleme(Probleme::VersionPlusRecente)),
    );
    inst(
        "i23-deja-installe",
        false,
        i(M::Installation, E::DejaInstalle),
    );
    inst(
        "i24-autre-installation",
        false,
        i(M::Installation, E::AutreInstallation),
    );
    inst(
        "i25-maj-bienvenue-session",
        false,
        EtatInstallation {
            session: Some("iPhone 15 Pro Max".into()),
            taille: 0,
            ..i(M::MiseAJour, E::Bienvenue)
        },
    );
    inst(
        "i26-maj-progression",
        false,
        EtatInstallation {
            etape: Etape::MoteurImage,
            progression: 0.35,
            annulable: true,
            ..i(M::MiseAJour, E::Progression)
        },
    );
    inst("i27-maj-terminee", false, i(M::MiseAJour, E::Termine));
    inst(
        "i28-maj-interrompue",
        false,
        i(
            M::MiseAJour,
            E::Probleme(Probleme::Interrompue { code: None }),
        ),
    );
    inst(
        "i29-reparation",
        false,
        EtatInstallation {
            etape: Etape::Reseau,
            progression: 0.5,
            ..i(M::Reparation, E::Progression)
        },
    );
    inst(
        "i30-reparation-terminee",
        true,
        i(M::Reparation, E::Termine),
    );
    inst(
        "i31-desinstaller",
        false,
        EtatInstallation {
            session: Some("iPhone 15 Pro Max".into()),
            ..i(M::Desinstallation, E::ConfirmerDesinstallation)
        },
    );
    inst(
        "i32-desinstaller-clair",
        true,
        i(M::Desinstallation, E::ConfirmerDesinstallation),
    );
    inst(
        "i33-desinstallation",
        false,
        EtatInstallation {
            etape: Etape::Nettoyage,
            progression: 0.7,
            ..i(M::Desinstallation, E::Progression)
        },
    );
    inst(
        "i34-desinstalle",
        false,
        i(M::Desinstallation, E::Desinstalle),
    );
    inst(
        "i35-desinstalle-redemarrer",
        false,
        EtatInstallation {
            redemarrage_requis: true,
            ..i(M::Desinstallation, E::Desinstalle)
        },
    );
    inst(
        "i36-desinstallation-interrompue",
        false,
        i(
            M::Desinstallation,
            E::Probleme(Probleme::Interrompue {
                code: Some("0x80070020".into()),
            }),
        ),
    );
    inst(
        "i37-desinstallation-refusee",
        false,
        i(M::Desinstallation, E::AccordRefuse),
    );

    let mut p = |nom, clair, largeur, hauteur, f: Principale| {
        v.push(Scenario {
            nom,
            clair,
            largeur,
            hauteur,
            fenetre: Fenetre::Principale(Box::new(f)),
        })
    };
    let page = |etat: EtatApp, page: crate::Page| Principale {
        etat,
        page,
        confirmation: crate::Confirmation::Aucune,
        cible: -1,
        saisie: String::new(),
        bref: None,
    };
    let accueil = |etat| page(etat, crate::Page::Accueil);
    let b = etat_base;
    let deux = || {
        vec![
            appareil("iPhone 15 Pro Max", Connexion::Session),
            appareil("iPhone 13", Connexion::Vu(MAINTENANT - 3 * JOUR)),
        ]
    };

    p("p01-pret", false, 960.0, 600.0, accueil(b()));
    for (nom, etat, clair) in [
        ("licence-activation", "initiale", false),
        ("licence-verification", "verification", false),
        ("licence-code", "invalide", true),
        ("licence-expiree", "expiree", false),
        ("licence-revoquee", "revoquee", true),
        ("licence-utilisee", "utilisee", false),
        ("licence-transfert", "transferee", false),
        ("licence-reseau", "connexion", true),
        ("licence-date", "horloge", false),
        ("licence-integrite", "signature", false),
        ("licence-profil", "profil", false),
        ("licence-configuration", "configuration", true),
        ("licence-existante", "deja_active", false),
    ] {
        let mut exemple = b();
        exemple.licence.etat = etat.into();
        p(nom, clair, 420.0, 440.0, accueil(exemple));
    }
    for (nom, clair) in [("licence-bureau", false), ("licence-bureau-clair", true)] {
        let mut exemple = b();
        exemple.licence.etat = "initiale".into();
        p(nom, clair, 960.0, 600.0, accueil(exemple));
    }
    p(
        "p01-acces",
        false,
        458.0,
        548.0,
        page(b(), crate::Page::Acces),
    );
    p(
        "p01-acces-local",
        true,
        420.0,
        440.0,
        page(
            EtatApp {
                acces: Acces::Desactive,
                ..b()
            },
            crate::Page::Acces,
        ),
    );
    p(
        "p02-session",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Session,
            session: Some("iPhone 15 Pro Max".into()),
            appareils: deux(),
            ..b()
        }),
    );
    p(
        "p03-mur-clair",
        true,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::Desactive,
            ..b()
        }),
    );
    p(
        "p04-indisponible",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Indisponible,
            ..b()
        }),
    );
    p(
        "p05-premier-lancement",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            appareils: vec![],
            acces: Acces::Desactive,
            ..b()
        }),
    );
    p(
        "p06-demarrage",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Demarrage,
            ..b()
        }),
    );
    p(
        "p07-pause",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Pause,
            ..b()
        }),
    );
    p(
        "p08-hors-ligne",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::HorsLigne,
            ..b()
        }),
    );
    p(
        "p09-reparation",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Reparation,
            ..b()
        }),
    );
    p(
        "p10-echec-reparation",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::EchecReparation,
            ..b()
        }),
    );
    p(
        "p11-acces-bientot",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::Actif {
                compte: "contact@example.test".into(),
                echeance: MAINTENANT + 11 * JOUR,
            },
            ..b()
        }),
    );
    p(
        "p12-acces-expire",
        true,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::Actif {
                compte: "contact@example.test".into(),
                echeance: MAINTENANT - 4 * JOUR,
            },
            ..b()
        }),
    );
    p(
        "p13-acces-connexion",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::Connexion,
            ..b()
        }),
    );
    p(
        "p14-sans-internet",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::SansInternet {
                compte: "contact@example.test".into(),
                echeance: ECHEANCE,
            },
            ..b()
        }),
    );
    p(
        "p15-a-reconnecter",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            acces: Acces::AReconnecter {
                compte: "contact@example.test".into(),
                echeance: ECHEANCE,
            },
            ..b()
        }),
    );
    let varies = || {
        let mut ancien = appareil("iPhone 11", Connexion::Vu(MAINTENANT - 40 * JOUR));
        ancien.appli_trop_ancienne = true;
        vec![
            appareil("iPhone 15 Pro Max", Connexion::Connecte),
            appareil(
                "iPad Air du salon, le plus long nom possible",
                Connexion::Vu(MAINTENANT - JOUR - 3 * 3600),
            ),
            appareil("iPhone 13", Connexion::Vu(MAINTENANT - 3 * JOUR)),
            appareil("iPhone SE", Connexion::Vu(MAINTENANT - 32 * JOUR)),
            appareil("iPad mini", Connexion::Jamais),
            ancien,
        ]
    };
    p(
        "p16-six-appareils",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            appareils: varies(),
            ..b()
        }),
    );
    p(
        "p17-maj-disponible",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            maj: Maj {
                etat: EtatMaj::Disponible,
                nouvelle: Some("0.2.0".into()),
                ..b().maj
            },
            reglages: Reglages {
                maj_auto: false,
                ..b().reglages
            },
            ..b()
        }),
    );
    p(
        "p18-maj-telechargement",
        false,
        960.0,
        600.0,
        accueil(EtatApp {
            maj: Maj {
                etat: EtatMaj::Telechargement,
                nouvelle: Some("0.2.0".into()),
                progression: 0.42,
                ..b().maj
            },
            ..b()
        }),
    );
    p(
        "p19-session-maj-apres",
        true,
        960.0,
        600.0,
        accueil(EtatApp {
            pc: EtatPc::Session,
            session: Some("iPhone 15 Pro Max".into()),
            appareils: deux(),
            maj: Maj {
                etat: EtatMaj::ApresSession,
                nouvelle: Some("0.2.0".into()),
                ..b().maj
            },
            ..b()
        }),
    );
    p(
        "p20-etroit",
        false,
        480.0,
        720.0,
        accueil(EtatApp {
            appareils: deux(),
            ..b()
        }),
    );
    p(
        "p21-etroit-clair-mur",
        true,
        480.0,
        720.0,
        accueil(EtatApp {
            acces: Acces::Desactive,
            ..b()
        }),
    );

    let assoc = |etape| {
        page(
            EtatApp {
                association: Some(association(etape)),
                ..b()
            },
            crate::Page::Association,
        )
    };
    p(
        "a01-attente",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Attente),
    );
    p(
        "a02-attente-clair",
        true,
        960.0,
        600.0,
        assoc(EtapeAssociation::Attente),
    );
    p(
        "a03-preparation",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Preparation),
    );
    p(
        "a04-connexion",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Connexion),
    );
    p(
        "a05-reussie",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Reussie),
    );
    p(
        "a06-expiree",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Expiree),
    );
    p(
        "a07-bloquee",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Bloquee),
    );
    p(
        "a08-trop-ancienne",
        true,
        960.0,
        600.0,
        assoc(EtapeAssociation::TropAncienne),
    );
    p(
        "a09-impossible",
        false,
        960.0,
        600.0,
        assoc(EtapeAssociation::Impossible),
    );
    p(
        "a10-etroit",
        false,
        480.0,
        720.0,
        assoc(EtapeAssociation::Attente),
    );

    p(
        "a11-compact",
        false,
        420.0,
        440.0,
        assoc(EtapeAssociation::Attente),
    );
    p(
        "a12-paysage",
        true,
        760.0,
        440.0,
        assoc(EtapeAssociation::Attente),
    );
    p(
        "a13-annule",
        true,
        420.0,
        520.0,
        assoc(EtapeAssociation::Bloquee),
    );
    p(
        "a14-associe",
        false,
        420.0,
        520.0,
        assoc(EtapeAssociation::Reussie),
    );

    let reglages = |etat| page(etat, crate::Page::Reglages);
    for (nom, etat, fin, limite) in [
        ("licence-permanente", "active", None, None),
        (
            "licence-temporaire",
            "active",
            Some(MAINTENANT + 30 * JOUR),
            None,
        ),
        (
            "licence-hors-ligne",
            "hors_ligne",
            None,
            Some(MAINTENANT + 6 * JOUR),
        ),
    ] {
        let mut exemple = b();
        exemple.licence = Licence {
            etat: etat.into(),
            autorise: true,
            fin,
            limite_hors_ligne: limite,
            poste: Some(12),
            code: None,
        };
        p(nom, false, 420.0, 1780.0, reglages(exemple));
    }
    p("r01-reglages", false, 960.0, 600.0, reglages(b()));
    p("r02-reglages-entiers", false, 960.0, 1520.0, reglages(b()));
    p(
        "r03-reglages-entiers-clair",
        true,
        960.0,
        1520.0,
        reglages(EtatApp {
            acces: Acces::Desactive,
            maj: Maj {
                etat: EtatMaj::Disponible,
                nouvelle: Some("0.2.0".into()),
                ..b().maj
            },
            ..b()
        }),
    );
    p(
        "r04-reglages-acces-bientot",
        false,
        960.0,
        1520.0,
        reglages(EtatApp {
            acces: Acces::Actif {
                compte: "contact@example.test".into(),
                echeance: MAINTENANT + 11 * JOUR,
            },
            maj: Maj {
                etat: EtatMaj::Erreur,
                ..b().maj
            },
            ..b()
        }),
    );
    p(
        "r05-licences",
        false,
        960.0,
        600.0,
        page(b(), crate::Page::Licences),
    );

    p(
        "m00-installation-facultative",
        false,
        430.0,
        560.0,
        accueil(EtatApp {
            pc: EtatPc::Demarrage,
            maj: Maj {
                etat: EtatMaj::Installation,
                nouvelle: Some("0.2.0".into()),
                obligatoire: false,
                ..b().maj
            },
            ..b()
        }),
    );
    let obligatoire = |etat_maj, progression, pc, session: Option<&str>| {
        accueil(EtatApp {
            pc,
            session: session.map(Into::into),
            maj: Maj {
                etat: etat_maj,
                nouvelle: Some("0.2.0".into()),
                progression,
                obligatoire: true,
                ..b().maj
            },
            ..b()
        })
    };
    p(
        "m01-obligatoire",
        false,
        960.0,
        600.0,
        obligatoire(EtatMaj::Disponible, 0.0, EtatPc::Pret, None),
    );
    p(
        "m02-obligatoire-session",
        false,
        960.0,
        600.0,
        obligatoire(
            EtatMaj::Disponible,
            0.0,
            EtatPc::Session,
            Some("iPhone 15 Pro Max"),
        ),
    );
    p(
        "m03-obligatoire-telechargement",
        false,
        960.0,
        600.0,
        obligatoire(EtatMaj::Telechargement, 0.42, EtatPc::Pret, None),
    );
    p(
        "m04-obligatoire-installation",
        true,
        960.0,
        600.0,
        obligatoire(EtatMaj::Installation, 0.9, EtatPc::Pret, None),
    );
    p(
        "m05-obligatoire-hors-ligne",
        false,
        960.0,
        600.0,
        obligatoire(EtatMaj::HorsLigne, 0.0, EtatPc::HorsLigne, None),
    );
    p(
        "m06-obligatoire-erreur",
        false,
        960.0,
        600.0,
        obligatoire(EtatMaj::Erreur, 0.0, EtatPc::Pret, None),
    );
    p(
        "m07-obligatoire-preparation",
        false,
        960.0,
        600.0,
        obligatoire(EtatMaj::Recherche, 0.0, EtatPc::Pret, None),
    );
    p(
        "m08-obligatoire-installation-sans-mesure",
        true,
        960.0,
        600.0,
        obligatoire(EtatMaj::Installation, 0.0, EtatPc::Pret, None),
    );

    let dialogue = |c, cible, saisie: &str, page_| Principale {
        etat: EtatApp {
            appareils: deux(),
            pc: EtatPc::Session,
            session: Some("iPhone 15 Pro Max".into()),
            ..b()
        },
        page: page_,
        confirmation: c,
        cible,
        saisie: saisie.into(),
        bref: None,
    };
    p(
        "d01-retirer",
        false,
        960.0,
        600.0,
        dialogue(crate::Confirmation::Retirer, 1, "", crate::Page::Accueil),
    );
    p(
        "d02-renommer",
        false,
        960.0,
        600.0,
        dialogue(
            crate::Confirmation::RenommerAppareil,
            1,
            "iPhone 13 de Léa",
            crate::Page::Accueil,
        ),
    );
    p(
        "d03-nom-du-pc-clair",
        true,
        960.0,
        600.0,
        dialogue(
            crate::Confirmation::RenommerPc,
            -1,
            "PC du salon",
            crate::Page::Reglages,
        ),
    );
    p(
        "d04-reinitialiser",
        false,
        960.0,
        600.0,
        dialogue(
            crate::Confirmation::Reinitialiser,
            -1,
            "",
            crate::Page::Reglages,
        ),
    );
    p(
        "d05-deconnecter",
        false,
        960.0,
        600.0,
        dialogue(
            crate::Confirmation::Deconnecter,
            -1,
            "",
            crate::Page::Reglages,
        ),
    );
    p(
        "d07-politique",
        false,
        960.0,
        600.0,
        dialogue(
            crate::Confirmation::Protection,
            -1,
            "",
            crate::Page::Reglages,
        ),
    );
    p(
        "d06-rapport",
        false,
        960.0,
        600.0,
        dialogue(crate::Confirmation::Rapport, -1, "", crate::Page::Reglages),
    );
    p(
        "d07-bref",
        false,
        960.0,
        600.0,
        Principale {
            bref: Some(Bref::AppareilRetire("iPhone 13".into())),
            ..accueil(b())
        },
    );
    v
}

// ----- Faux moteurs de l'aperçu interactif -----

pub struct SimulationApp {
    pub etat: RefCell<EtatApp>,
    pub interface: RefCell<Weak<Interface>>,
    minuteries: RefCell<Vec<slint::Timer>>,
}

impl SimulationApp {
    pub fn nouvelle(etat: EtatApp) -> Rc<Self> {
        Rc::new(Self {
            etat: RefCell::new(etat),
            interface: RefCell::new(Weak::new()),
            minuteries: RefCell::new(Vec::new()),
        })
    }

    fn publier(&self) {
        if let Some(i) = self.interface.borrow().upgrade() {
            i.appliquer(&self.etat.borrow());
        }
    }

    fn bref(&self, b: Bref) {
        if let Some(i) = self.interface.borrow().upgrade() {
            i.bref(&b);
        }
    }

    /// Change l'état après un délai (une étape simulée)
    fn plus_tard(self: &Rc<Self>, ms: u64, f: impl FnOnce(&mut EtatApp) + 'static) {
        let moi = Rc::downgrade(self);
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), {
            let mut f = Some(f);
            move || {
                if let (Some(moi), Some(f)) = (moi.upgrade(), f.take()) {
                    f(&mut moi.etat.borrow_mut());
                    moi.publier();
                }
            }
        });
        self.minuteries.borrow_mut().push(t);
    }

    fn nouvelle_association(self: &Rc<Self>) {
        let maintenant = crate::horloge::maintenant();
        self.etat.borrow_mut().association = Some(Association {
            expire_a: maintenant + 300,
            ..association(EtapeAssociation::Preparation)
        });
        self.publier();
        self.plus_tard(500, |e| {
            if let Some(a) = &mut e.association {
                a.etape = EtapeAssociation::Attente;
            }
        });
        // Un iPhone scanne le code au bout de 8 s
        self.plus_tard(8000, |e| {
            if let Some(a) = &mut e.association
                && a.etape == EtapeAssociation::Attente
            {
                a.etape = EtapeAssociation::Connexion;
            }
        });
        self.plus_tard(10000, |e| {
            if let Some(a) = &mut e.association
                && a.etape == EtapeAssociation::Connexion
            {
                a.etape = EtapeAssociation::Reussie;
                e.appareils
                    .push(appareil("iPhone 15 Pro Max", Connexion::Connecte));
            }
        });
    }
}

pub struct MoteurSimule(pub Rc<SimulationApp>);

impl Moteur for MoteurSimule {
    fn commande(&self, commande: Commande) {
        let s = &self.0;
        match commande {
            Commande::PageOuverte(Page::Association) => s.nouvelle_association(),
            Commande::PageOuverte(_) => {
                s.minuteries.borrow_mut().clear();
                s.etat.borrow_mut().association = None;
                s.publier();
            }
            Commande::ActiverLicence(_) => {
                s.etat.borrow_mut().licence.etat = "invalide".into();
                s.publier();
            }
            Commande::NouveauCode => s.nouvelle_association(),
            Commande::TerminerSession | Commande::Quitter { .. } => {
                {
                    let mut e = s.etat.borrow_mut();
                    e.pc = EtatPc::Pret;
                    e.session = None;
                    for a in &mut e.appareils {
                        if a.connexion == Connexion::Session {
                            a.connexion = Connexion::Vu(crate::horloge::maintenant());
                        }
                    }
                }
                s.publier();
            }
            Commande::MettreEnPause => {
                s.etat.borrow_mut().pc = EtatPc::Pause;
                s.publier();
            }
            Commande::Reprendre => {
                s.etat.borrow_mut().pc = EtatPc::Demarrage;
                s.publier();
                s.plus_tard(1200, |e| e.pc = EtatPc::Pret);
            }
            Commande::Reparer => {
                s.etat.borrow_mut().pc = EtatPc::Reparation;
                s.publier();
                let moi = s.clone();
                s.plus_tard(2500, move |e| {
                    e.pc = EtatPc::Pret;
                    moi.bref(Bref::Repare);
                });
            }
            Commande::EnvoyerRapport => s.bref(Bref::RapportEnvoye),
            Commande::ActiverAcces | Commande::ProlongerAcces => {
                s.etat.borrow_mut().acces = Acces::Connexion;
                s.publier();
                s.plus_tard(2500, |e| {
                    e.acces = Acces::Actif {
                        compte: "contact@example.test".into(),
                        echeance: crate::horloge::maintenant() + 180 * JOUR,
                    }
                });
            }
            Commande::DeconnecterAcces => {
                s.etat.borrow_mut().acces = Acces::Desactive;
                s.publier();
            }
            Commande::RenommerPc(nom) => {
                s.etat.borrow_mut().nom_pc = nom;
                s.publier();
            }
            Commande::RenommerAppareil { id, nom } => {
                if let Some(a) = s
                    .etat
                    .borrow_mut()
                    .appareils
                    .iter_mut()
                    .find(|a| a.id == id)
                {
                    a.nom = nom;
                }
                s.publier();
            }
            Commande::RetirerAppareil { id } => {
                let nom = {
                    let mut e = s.etat.borrow_mut();
                    let nom = e
                        .appareils
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| a.nom.clone());
                    e.appareils.retain(|a| a.id != id);
                    nom
                };
                s.publier();
                if let Some(nom) = nom {
                    s.bref(Bref::AppareilRetire(nom));
                }
            }
            Commande::Reglage(r) => {
                {
                    let mut e = s.etat.borrow_mut();
                    match r {
                        ReglageModifie::DemarrerAvecWindows(v) => {
                            e.reglages.demarrer_avec_windows = v
                        }
                        ReglageModifie::IconeNotification(v) => e.reglages.icone_notification = v,
                        ReglageModifie::Apparence(a) => e.reglages.apparence = a,
                        ReglageModifie::Ecran(i) => e.reglages.ecran.index = i,
                        ReglageModifie::Qualite(i) => e.reglages.qualite.index = i,
                        ReglageModifie::MajAuto(v) => e.reglages.maj_auto = v,
                        ReglageModifie::Protection(v) => e.reglages.protection = Some(v),
                    }
                }
                s.publier();
            }
            Commande::RechercherMaj => {
                s.etat.borrow_mut().maj.etat = EtatMaj::Recherche;
                s.publier();
                s.plus_tard(1500, |e| {
                    e.maj.etat = EtatMaj::Disponible;
                    e.maj.nouvelle = Some("0.2.0".into());
                });
            }
            Commande::InstallerMaj => {
                {
                    let mut e = s.etat.borrow_mut();
                    e.maj.etat = EtatMaj::Telechargement;
                    e.maj.progression = 0.0;
                }
                s.publier();
                for k in 1..=10u64 {
                    s.plus_tard(k * 400, move |e| {
                        e.maj.progression = k as f32 / 10.0;
                        e.maj.etat = if k < 7 {
                            EtatMaj::Telechargement
                        } else {
                            EtatMaj::Installation
                        };
                    });
                }
                s.plus_tard(4600, |e| {
                    e.maj = Maj {
                        version: "0.2.0".into(),
                        etat: EtatMaj::AJour,
                        nouvelle: None,
                        progression: 0.0,
                        obligatoire: false,
                    }
                });
            }
            Commande::Reinitialiser { garder } => {
                {
                    let mut e = s.etat.borrow_mut();
                    if !garder {
                        e.appareils.clear();
                    }
                    e.acces = Acces::Desactive;
                    e.reglages.maj_auto = true;
                    e.reglages.demarrer_avec_windows = true;
                    e.reglages.icone_notification = true;
                    e.reglages.apparence = Apparence::Sombre;
                }
                s.publier();
                s.bref(Bref::Reinitialise);
            }
            Commande::Desinstaller | Commande::MasquerIcone => {}
        }
    }
}

pub struct SimulationInstallation {
    pub etat: RefCell<EtatInstallation>,
    pub interface: RefCell<Weak<InterfaceInstallation>>,
    minuteries: RefCell<Vec<slint::Timer>>,
}

impl SimulationInstallation {
    pub fn nouvelle(etat: EtatInstallation) -> Rc<Self> {
        Rc::new(Self {
            etat: RefCell::new(etat),
            interface: RefCell::new(Weak::new()),
            minuteries: RefCell::new(Vec::new()),
        })
    }

    fn publier(&self) {
        if let Some(i) = self.interface.borrow().upgrade() {
            i.appliquer(&self.etat.borrow());
        }
    }

    fn plus_tard(self: &Rc<Self>, ms: u64, f: impl FnOnce(&mut EtatInstallation) + 'static) {
        let moi = Rc::downgrade(self);
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), {
            let mut f = Some(f);
            move || {
                if let (Some(moi), Some(f)) = (moi.upgrade(), f.take()) {
                    f(&mut moi.etat.borrow_mut());
                    moi.publier();
                }
            }
        });
        self.minuteries.borrow_mut().push(t);
    }

    fn derouler(self: &Rc<Self>) {
        let etapes = [
            (Etape::Preparation, true),
            (Etape::MoteurImage, true),
            (Etape::EcranVirtuel, false),
            (Etape::Manettes, false),
            (Etape::Reseau, true),
            (Etape::Demarrage, true),
        ];
        {
            let mut e = self.etat.borrow_mut();
            e.ecran = EcranInstallation::AttenteAccord;
        }
        self.publier();
        for k in 0..=24u64 {
            self.plus_tard(1500 + k * 350, move |e| {
                let p = k as f32 / 24.0;
                let (etape, annulable) = etapes[((p * 5.99) as usize).min(5)];
                e.ecran = EcranInstallation::Progression;
                e.progression = p;
                e.etape = if e.mode == ModeInstallation::Desinstallation {
                    if p < 0.3 {
                        Etape::Arret
                    } else {
                        Etape::Nettoyage
                    }
                } else {
                    etape
                };
                e.annulable = annulable && e.mode != ModeInstallation::Desinstallation;
            });
        }
        self.plus_tard(1500 + 25 * 350, |e| {
            e.ecran = if e.mode == ModeInstallation::Desinstallation {
                EcranInstallation::Desinstalle
            } else {
                EcranInstallation::Termine
            };
        });
    }
}

pub struct MoteurInstallationSimule(pub Rc<SimulationInstallation>);

impl MoteurInstallation for MoteurInstallationSimule {
    fn action(&self, action: ActionInstallation) {
        let s = &self.0;
        match action {
            ActionInstallation::Lancer
            | ActionInstallation::Reessayer
            | ActionInstallation::Reparer
            | ActionInstallation::Desinstaller { .. } => {
                if matches!(action, ActionInstallation::Reparer) {
                    s.etat.borrow_mut().mode = ModeInstallation::Reparation;
                }
                let etape = {
                    let etat = s.etat.borrow();
                    if etat.session.is_some() {
                        Some(EcranInstallation::AttenteSession)
                    } else if etat.mode != ModeInstallation::Desinstallation {
                        Some(EcranInstallation::AccordCertificat)
                    } else {
                        None
                    }
                };
                if let Some(etape) = etape {
                    s.etat.borrow_mut().ecran = etape;
                    s.publier();
                } else {
                    s.derouler();
                }
            }
            ActionInstallation::AccepterCertificat => {
                let accepte = {
                    let etat = s.etat.borrow();
                    etat.ecran == EcranInstallation::AccordCertificat && etat.session.is_none()
                };
                if accepte {
                    s.derouler();
                }
            }
            ActionInstallation::Annuler => {
                s.minuteries.borrow_mut().clear();
                let desinstallation = s.etat.borrow().mode == ModeInstallation::Desinstallation;
                if desinstallation
                    && s.etat.borrow().ecran == EcranInstallation::ConfirmerDesinstallation
                {
                    slint::quit_event_loop().ok();
                    return;
                }
                s.etat.borrow_mut().ecran = EcranInstallation::Annulation;
                s.publier();
                s.plus_tard(1500, |e| e.ecran = EcranInstallation::Bienvenue);
            }
            ActionInstallation::EnvoyerRapport => {
                s.etat.borrow_mut().rapport_envoye = true;
                s.publier();
            }
            _ => {
                slint::quit_event_loop().ok();
            }
        }
    }
}
