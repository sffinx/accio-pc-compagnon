//! Mise en mots des faits du moteur : dates, durées, tailles, codes, problèmes de l'installateur.
//! Règles : charte des messages (titre = ce qui s'est passé, texte = conséquence ou quoi faire, en « tu »).

use crate::contrat::{Etape, ModeInstallation, Probleme};

/// Date et heure locales
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateLocale {
    pub annee: i32,
    pub mois: u32,
    pub jour: u32,
    pub heure: u32,
    pub minute: u32,
}

impl DateLocale {
    /// Jours depuis le 1er janvier 1970 (calendrier civil), pour compter les jours « au calendrier »
    pub fn jour_civil(&self) -> i64 {
        let y = if self.mois <= 2 {
            self.annee - 1
        } else {
            self.annee
        } as i64;
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let m = self.mois as i64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + self.jour as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }

    /// Date en temps universel (sans décalage horaire) : pour les essais et hors de Windows
    pub fn universelle(secondes: u64) -> Self {
        let jours = (secondes / 86400) as i64;
        let reste = secondes % 86400;
        let z = jours + 719468;
        let era = if z >= 0 { z } else { z - 146096 } / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let jour = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let mois = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let annee = (yoe + era * 400 + if mois <= 2 { 1 } else { 0 }) as i32;
        Self {
            annee,
            mois,
            jour,
            heure: (reste / 3600) as u32,
            minute: (reste % 3600 / 60) as u32,
        }
    }
}

const MOIS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

fn jour_du_mois(j: u32) -> String {
    if j == 1 { "1er".into() } else { j.to_string() }
}

/// « 25 mai »
pub fn date_courte(d: DateLocale) -> String {
    format!(
        "{} {}",
        jour_du_mois(d.jour),
        MOIS[(d.mois as usize - 1) % 12]
    )
}

/// « 25 mai 2027 »
pub fn date_longue(d: DateLocale) -> String {
    format!("{} {}", date_courte(d), d.annee)
}

/// Dernière connexion, jours comptés au calendrier comme sur l'iPhone :
/// « Aujourd'hui à 14:02 », « Hier à 21:40 », « Il y a 3 jours », « Le 12 novembre », « Le 3 mars 2025 »
pub fn derniere_connexion(vu: DateLocale, maintenant: DateLocale) -> String {
    let ecart = maintenant.jour_civil() - vu.jour_civil();
    let heure = format!("{:02}:{:02}", vu.heure, vu.minute);
    match ecart {
        i64::MIN..=0 => format!("Aujourd'hui à {heure}"),
        1 => format!("Hier à {heure}"),
        2..=6 => format!("Il y a {ecart} jours"),
        _ if vu.annee == maintenant.annee => format!("Le {}", date_courte(vu)),
        _ => format!("Le {}", date_longue(vu)),
    }
}

/// Compte à rebours « 4:32 »
pub fn restant(secondes: u64) -> String {
    format!("{}:{:02}", secondes / 60, secondes % 60)
}

/// « 30 s », « 2 min »
pub fn attente(secondes: u64) -> String {
    if secondes < 60 {
        format!("{secondes} s")
    } else {
        format!("{} min", secondes.div_ceil(60))
    }
}

/// Code manuel lisible : « ABCD-EFGH-JKLM » devient « ABCD EFGH JKLM »
pub fn code_manuel(code: &str) -> String {
    code.replace('-', " ")
}

/// Taille comme l'Explorateur de Windows (1 Mo = 1 048 576 octets) : « 410 Mo », « 1,2 Go »
pub fn taille(octets: u64) -> String {
    const MO: f64 = 1024.0 * 1024.0;
    let mo = octets as f64 / MO;
    if mo >= 1000.0 {
        let go = mo / 1024.0;
        let texte = format!("{:.1}", go).replace('.', ",");
        format!("{} Go", texte.trim_end_matches(",0"))
    } else {
        format!("{} Mo", mo.ceil().max(1.0) as u64)
    }
}

/// Étape en cours, en un mot ou deux
pub fn etape(e: Etape) -> &'static str {
    match e {
        Etape::Preparation => "Préparation",
        Etape::MoteurImage => "Moteur d'image",
        Etape::EcranVirtuel => "Écran virtuel",
        Etape::Manettes => "Manettes",
        Etape::Reseau => "Réseau",
        Etape::Demarrage => "Démarrage",
        Etape::Telechargement => "Téléchargement",
        Etape::Arret => "Arrêt",
        Etape::Nettoyage => "Nettoyage",
    }
}

/// Boutons proposés pour un problème de l'installateur
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoutonProbleme {
    Aucun,
    Fermer,
    Reessayer,
    EnvoyerRapport,
    Redemarrer,
    Ouvrir,
}

pub struct TexteProbleme {
    pub titre: String,
    pub texte: String,
    pub code: String,
    pub boutons: [BoutonProbleme; 2],
}

pub fn probleme(p: &Probleme, mode: ModeInstallation) -> TexteProbleme {
    use BoutonProbleme as B;
    let t = |titre: &str, texte: String, code: &Option<String>, boutons| TexteProbleme {
        titre: titre.into(),
        texte,
        code: code.clone().unwrap_or_default(),
        boutons,
    };
    let aucun = None;
    match p {
        Probleme::WindowsTropAncien { version } => t(
            "Windows 11 requis",
            format!("Ce PC utilise {version}. Accio PC nécessite Windows 11. Utilisez un PC compatible."),
            &aucun,
            [B::Fermer, B::Aucun],
        ),
        Probleme::Processeur => t(
            "Processeur non compatible",
            "Cette version nécessite un processeur x64 (Intel ou AMD). Elle ne prend pas en charge les processeurs ARM.".into(),
            &aucun,
            [B::Fermer, B::Aucun],
        ),
        Probleme::ModeS => t(
            "Windows en mode S",
            "Le mode S autorise uniquement les applications du Microsoft Store. La sortie du mode S est gratuite et irréversible. Vous pouvez aussi utiliser un autre PC.".into(),
            &aucun,
            [B::Fermer, B::Aucun],
        ),
        Probleme::ProfilIncomplet => t(
            "Installation à terminer",
            "Les composants système sont installés. Fermez Accio PC et réessayez pour terminer la configuration de votre compte Windows.".into(),
            &aucun,
            [B::Reessayer, B::Fermer],
        ),
        Probleme::Operation { message } => t(
            "Opération interrompue",
            message.clone(),
            &aucun,
            [B::Reessayer, B::Fermer],
        ),
        Probleme::EspaceInsuffisant {
            lecteur,
            necessaire,
            disponible,
        } => t(
            "Espace disque insuffisant",
            format!(
                "Libérez au moins {} sur le disque {lecteur} pour continuer.\nEspace requis : {} · Espace disponible : {}",
                taille(necessaire.saturating_sub(*disponible)),
                taille(*necessaire),
                taille(*disponible)
            ),
            &aucun,
            [B::Reessayer, B::Fermer],
        ),
        Probleme::RedemarrageEnAttente => t(
            "Redémarrage requis par Windows",
            "Windows doit terminer une mise à jour. Enregistrez votre travail, puis redémarrez le PC avant de relancer l’installation.".into(),
            &aucun,
            [B::Redemarrer, B::Fermer],
        ),
        Probleme::Interrompue { code } if matches!(code.as_deref(),Some("0x80070020"|"0x80070005"|"0x80070070")) => t(
            match mode {
                ModeInstallation::Installation=>"Échec de l’installation",
                ModeInstallation::MiseAJour=>"Échec de la mise à jour",
                ModeInstallation::Reparation=>"Échec de la réparation",
                ModeInstallation::Desinstallation=>"Échec de la désinstallation",
            },
            match code.as_deref() {
                Some("0x80070020")=>"Une autre application utilise un fichier nécessaire. Fermez les applications concernées, puis réessayez.",
                Some("0x80070005")=>"Windows a refusé l’accès à un fichier. Vérifiez les autorisations du compte, puis réessayez.",
                _=>"Le disque est plein. Libérez de l’espace sur le disque système et réessayez.",
            }.into(),code,[B::Reessayer,B::EnvoyerRapport]),
        Probleme::Interrompue { code } => match mode {
            ModeInstallation::Installation => t(
                "Échec de l’installation",
                "L’installation n’a pas abouti. Réessayez ou envoyez un rapport pour signaler le problème.".into(),
                code,
                [B::Reessayer, B::EnvoyerRapport],
            ),
            ModeInstallation::MiseAJour => t(
                "Échec de la mise à jour",
                "La nouvelle version n’a pas pu être activée. Réessayez ou envoyez un rapport si le problème persiste.".into(),
                code,
                [B::Reessayer, B::EnvoyerRapport],
            ),
            ModeInstallation::Reparation => t(
                "Échec de la réparation",
                "Accio PC n’a pas pu rétablir le service. Réessayez ou envoyez un rapport.".into(),
                code,
                [B::Reessayer, B::EnvoyerRapport],
            ),
            ModeInstallation::Desinstallation => t(
                "Échec de la désinstallation",
                "Certains composants peuvent encore être présents. Fermez Accio PC et relancez la désinstallation.".into(),
                code,
                [B::Reessayer, B::EnvoyerRapport],
            ),
        },
        Probleme::PiloteRefuse { code } => t(
            "Pilote d’affichage virtuel bloqué",
            "Windows a refusé le pilote de la version alpha. L’écran virtuel ne peut pas être activé. Envoyez un rapport pour signaler le blocage.".into(),
            code,
            [B::EnvoyerRapport, B::Fermer],
        ),
        Probleme::FichierAbime => t(
            "Fichier d’installation endommagé",
            "La vérification du fichier a échoué. Téléchargez à nouveau l’installateur depuis la source officielle d’Accio PC.".into(),
            &aucun,
            [B::Fermer, B::Aucun],
        ),
        Probleme::VersionPlusRecente => t(
            "Une version plus récente est déjà installée",
            "Ouvrez la version installée pour conserver vos réglages.".into(),
            &aucun,
            [B::Ouvrir, B::Fermer],
        ),
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    fn d(annee: i32, mois: u32, jour: u32, heure: u32, minute: u32) -> DateLocale {
        DateLocale {
            annee,
            mois,
            jour,
            heure,
            minute,
        }
    }

    #[test]
    fn derniere_connexion_au_calendrier() {
        let m = d(2026, 12, 14, 9, 5);
        assert_eq!(
            derniere_connexion(d(2026, 12, 14, 0, 3), m),
            "Aujourd'hui à 00:03"
        );
        assert_eq!(
            derniere_connexion(d(2026, 12, 13, 23, 59), m),
            "Hier à 23:59"
        );
        assert_eq!(
            derniere_connexion(d(2026, 12, 11, 8, 0), m),
            "Il y a 3 jours"
        );
        assert_eq!(derniere_connexion(d(2026, 12, 7, 8, 0), m), "Le 7 décembre");
        assert_eq!(
            derniere_connexion(d(2026, 11, 1, 8, 0), m),
            "Le 1er novembre"
        );
        assert_eq!(derniere_connexion(d(2025, 3, 3, 8, 0), m), "Le 3 mars 2025");
        // Horloge en retard sur l'appareil : jamais « dans le futur »
        assert_eq!(
            derniere_connexion(d(2026, 12, 15, 8, 0), m),
            "Aujourd'hui à 08:00"
        );
        // Changement d'année
        assert_eq!(
            derniere_connexion(d(2026, 12, 31, 22, 0), d(2027, 1, 1, 1, 0)),
            "Hier à 22:00"
        );
    }

    #[test]
    fn dates_universelles() {
        // 2027-05-25 00:00:00 UTC
        let u = DateLocale::universelle(1_811_203_200);
        assert_eq!((u.annee, u.mois, u.jour), (2027, 5, 25));
        assert_eq!(date_longue(u), "25 mai 2027");
        assert_eq!(DateLocale::universelle(0).jour_civil(), 0);
        assert_eq!(u.jour_civil(), 1_811_203_200 / 86400);
    }

    #[test]
    fn tailles_et_codes() {
        assert_eq!(taille(410 * 1024 * 1024), "410 Mo");
        assert_eq!(taille(120 * 1024 * 1024 + 1), "121 Mo");
        assert_eq!(taille(1288 * 1024 * 1024), "1,3 Go");
        assert_eq!(taille(2048 * 1024 * 1024), "2 Go");
        assert_eq!(restant(272), "4:32");
        assert_eq!(restant(9), "0:09");
        assert_eq!(attente(30), "30 s");
        assert_eq!(attente(61), "2 min");
        assert_eq!(code_manuel("K7F2-9QXM-4TRD"), "K7F2 9QXM 4TRD");
    }

    #[test]
    fn espace_insuffisant_comme_la_maquette() {
        let p = Probleme::EspaceInsuffisant {
            lecteur: "C:".into(),
            necessaire: 410 * 1024 * 1024,
            disponible: 120 * 1024 * 1024,
        };
        let t = probleme(&p, ModeInstallation::Installation);
        assert_eq!(
            t.texte,
            "Libérez au moins 290 Mo sur le disque C: pour continuer.\nEspace requis : 410 Mo · Espace disponible : 120 Mo"
        );
    }
}
