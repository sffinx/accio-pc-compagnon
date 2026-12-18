//! Contrat entre l'interface et le moteur d'Accio PC (service, socle, canal).
//!
//! Le moteur ne connaît pas Slint : il publie un état complet (`EtatApp`, `EtatInstallation`),
//! l'interface l'affiche et lui renvoie des commandes. Les textes visibles restent dans
//! l'interface : le moteur ne transmet que des faits (états, dates en secondes Unix, tailles en octets).
//!
//! Correspondance avec le canal (`docs/canal.md`) : voir `docs/interface.md`, section « Contrat ».

pub type MesuresMobile = (i64, [Option<u32>; 12], Option<[u32; 2]>);

/// Seules ces données peuvent atteindre l’affichage ou un diagnostic.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Licence {
    pub etat: String,
    pub autorise: bool,
    pub fin: Option<u64>,
    pub limite_hors_ligne: Option<u64>,
    pub poste: Option<u64>,
    pub code: Option<i64>,
}

impl Licence {
    pub fn bloquee(&self) -> bool {
        !self.etat.is_empty() && !self.autorise
    }
}

#[derive(Clone, PartialEq)]
pub struct CodeLicence(pub String);

impl std::fmt::Debug for CodeLicence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[confidentiel]")
    }
}

/// État complet de la fenêtre principale et de l'icône de notification.
#[derive(Clone, Debug, PartialEq)]
pub struct EtatApp {
    pub licence: Licence,
    pub mesures_mobile: Option<MesuresMobile>,
    pub pc: EtatPc,
    pub nom_pc: String,
    /// Appareil en session (son nom), si `pc == Session`
    pub session: Option<String>,
    pub appareils: Vec<Appareil>,
    pub acces: Acces,
    /// Association en cours (page « Associer » ouverte)
    pub association: Option<Association>,
    pub maj: Maj,
    pub reglages: Reglages,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtatPc {
    /// Le service démarre
    Demarrage,
    Pret,
    Session,
    /// Mis en pause depuis l'icône : aucun appareil ne peut se connecter
    Pause,
    /// Le service ne répond pas, ou une pièce manque : « Réparer »
    Indisponible,
    Reparation,
    EchecReparation,
    /// Aucun réseau
    HorsLigne,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Appareil {
    /// Identifiant stable (empreinte du certificat de l'appareil)
    pub id: String,
    pub nom: String,
    pub tablette: bool,
    pub connexion: Connexion,
    /// L'appli de l'appareil est trop ancienne pour ce PC
    pub appli_trop_ancienne: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connexion {
    Connecte,
    Session,
    /// Dernière connexion, en secondes Unix
    Vu(u64),
    Jamais,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Acces {
    Desactive,
    /// Démarrage de l’accès distant ou approbation en attente dans le navigateur.
    Connexion,
    /// Accès relié. L'interface déduit « bientôt fini » (14 derniers jours) et « arrêté » de l'échéance.
    Actif {
        compte: String,
        echeance: u64,
    },
    /// Relié, mais Internet manque : l'accès sur le même réseau continue
    SansInternet {
        compte: String,
        echeance: u64,
    },
    /// Le compte a été déconnecté du côté du fournisseur
    AReconnecter {
        compte: String,
        echeance: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Association {
    pub etape: EtapeAssociation,
    /// `qr_svg` de `association.demarrer`
    pub qr_svg: String,
    /// `code` de `association.demarrer` (« ABCD-EFGH-JKLM »)
    pub code: String,
    /// `expire_a`, secondes Unix
    pub expire_a: u64,
    /// Nom de l'appareil associé (étape `Reussie`)
    pub appareil: String,
    /// Après trop d'essais : nouveau code possible à cette date (secondes Unix)
    pub nouvel_essai_a: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtapeAssociation {
    Preparation,
    Attente,
    /// Un appareil a scanné le code : certificat et code vérifiés
    Connexion,
    Reussie,
    Expiree,
    Bloquee,
    /// L'appli de l'appareil doit être mise à jour
    TropAncienne,
    /// Le service ne peut pas préparer de code
    Impossible,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Maj {
    /// Version installée (« 0.1.0 »)
    pub version: String,
    pub etat: EtatMaj,
    /// Version proposée
    pub nouvelle: Option<String>,
    /// De 0 à 1 pendant le téléchargement et l'installation
    pub progression: f32,
    /// Rien d'autre n'est utilisable avant de l'installer
    pub obligatoire: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtatMaj {
    AJour,
    Recherche,
    Disponible,
    Telechargement,
    Installation,
    /// Une session est en cours : la mise à jour attend sa fin
    ApresSession,
    Erreur,
    HorsLigne,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reglages {
    pub demarrer_avec_windows: bool,
    pub icone_notification: bool,
    pub apparence: Apparence,
    pub ecran: Choix,
    pub qualite: Choix,
    pub maj_auto: bool,
    /// Politique App Control d'Accio PC
    pub protection: Option<bool>,
    pub motif_protection: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Apparence {
    Systeme,
    #[default]
    Sombre,
    Clair,
}

/// Menu de choix dont les options viennent du moteur (déjà en français)
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Choix {
    pub options: Vec<String>,
    pub index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Accueil,
    Association,
    Reglages,
    Acces,
    Licences,
}

/// Ce que l'utilisateur a demandé dans la fenêtre ou depuis l'icône de notification.
#[derive(Clone, Debug, PartialEq)]
pub enum Commande {
    /// Page ouverte. `Association` : démarrer l'association ; la quitter : l'annuler.
    PageOuverte(Page),
    ActiverLicence(CodeLicence),
    NouveauCode,
    TerminerSession,
    Quitter {
        en_session: bool,
        appareil: String,
    },
    MettreEnPause,
    Reprendre,
    Reparer,
    EnvoyerRapport,
    ActiverAcces,
    ProlongerAcces,
    DeconnecterAcces,
    RenommerPc(String),
    RenommerAppareil {
        id: String,
        nom: String,
    },
    RetirerAppareil {
        id: String,
    },
    Reglage(ReglageModifie),
    RechercherMaj,
    InstallerMaj,
    /// Oublie les appareils et les réglages
    Reinitialiser {
        garder: bool,
    },
    /// Lancer l'installateur en mode désinstallation (il confirme lui-même)
    Desinstaller,
    /// L'icône de notification est masquée par l'utilisateur
    MasquerIcone,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReglageModifie {
    DemarrerAvecWindows(bool),
    IconeNotification(bool),
    Apparence(Apparence),
    Ecran(usize),
    Qualite(usize),
    MajAuto(bool),
    Protection(bool),
}

/// Message bref en bas de la fenêtre : une information qui ne demande rien
#[derive(Clone, Debug, PartialEq)]
pub enum Bref {
    RapportEnvoye,
    RapportImpossible,
    AccesImpossible,
    ServiceOccupe,
    ServiceIndisponible,
    MaintenanceIndisponible,
    IconeIndisponible,
    Repare,
    AucuneReparation,
    RedemarrageDemande,
    ReparationImpossible,
    FinImpossible,
    Reinitialise,
    ReinitialisationIncomplete,
    AppareilRetire(String),
    MajImpossible,
    LicenceImpossible,
    ReglageImpossible,
    ImageEnregistree,
}

impl EtatApp {
    /// Même règle pour les commandes de la fenêtre et de l'icône.
    pub fn autorise(&self, commande: &Commande) -> bool {
        if self.maj.etat == EtatMaj::Installation {
            return matches!(commande, Commande::EnvoyerRapport);
        }
        if self.licence.bloquee()
            && !matches!(
                commande,
                Commande::ActiverLicence(_)
                    | Commande::RechercherMaj
                    | Commande::InstallerMaj
                    | Commande::EnvoyerRapport
                    | Commande::Desinstaller
                    | Commande::TerminerSession
                    | Commande::Quitter { .. }
                    | Commande::Reparer
            )
        {
            return false;
        }
        if let Commande::Reglage(ReglageModifie::Protection(nouveau)) = commande
            && (!matches!(self.pc, EtatPc::Pret | EtatPc::Pause)
                || self.session.is_some()
                || self.reglages.protection != Some(!nouveau)
                || self.maj.etat == EtatMaj::Telechargement)
        {
            return false;
        }
        if matches!(commande, Commande::Reparer)
            && matches!(
                self.pc,
                EtatPc::Reparation | EtatPc::Demarrage | EtatPc::Pause
            )
        {
            return false;
        }
        if matches!(commande, Commande::Reinitialiser { .. }) && self.pc != EtatPc::Pret {
            return false;
        }
        if matches!(
            commande,
            Commande::InstallerMaj | Commande::Reinitialiser { .. } | Commande::Reparer
        ) && (self.pc == EtatPc::Session
            || self.session.is_some()
            || self.maj.etat == EtatMaj::Telechargement)
        {
            return false;
        }
        !self.maj.obligatoire
            || matches!(
                commande,
                Commande::RechercherMaj
                    | Commande::InstallerMaj
                    | Commande::EnvoyerRapport
                    | Commande::Desinstaller
                    | Commande::TerminerSession
                    | Commande::Quitter { .. }
            )
    }
}

/// Notification de Windows. Seulement ces cas (maquette, « Textes, tous les cas »).
#[derive(Clone, Debug, PartialEq)]
pub enum Notification {
    /// Une fois tous les 3 jours pendant les 14 derniers jours, puis chaque jour les 3 derniers
    AccesBientotFini {
        echeance: u64,
    },
    /// Le PC est indisponible et l'utilisateur doit agir
    Probleme,
    /// Un appareil vient d'être associé avec le code manuel
    NouvelAppareil {
        nom: String,
    },
    MajObligatoire,
}

/// Implémenté par le moteur. Appelé dans le fil de l'interface : ne jamais bloquer.
pub trait Moteur: 'static {
    fn commande(&self, commande: Commande);
}

// ----- Installateur -----

#[derive(Clone, Debug, PartialEq)]
pub struct EtatInstallation {
    pub mode: ModeInstallation,
    pub ecran: EcranInstallation,
    /// Place prise sur le disque, en octets
    pub taille: u64,
    pub etape: Etape,
    /// De 0 à 1
    pub progression: f32,
    /// Faux pendant l'écriture des pilotes
    pub annulable: bool,
    /// Aucun changement de fichiers ou de pilote tant que cette session est ouverte.
    pub session: Option<String>,
    /// Le service est prêt et confirme qu’il s’agit du premier appareil.
    pub proposer_association: bool,
    pub avec_activation: bool,
    /// État confirmé par le service après la copie du profil.
    pub activation_requise: bool,
    pub rapport_envoye: bool,
    /// Désinstallation : un redémarrage finira le nettoyage
    pub redemarrage_requis: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeInstallation {
    Installation,
    MiseAJour,
    Reparation,
    Desinstallation,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EcranInstallation {
    /// Contrôles avant toute écriture (montré seulement s'ils durent plus de 0,25 s)
    Verification,
    Bienvenue,
    AccordCertificat,
    AccordPolitique,
    AttenteSession,
    Reprise,
    /// La fenêtre d'autorisation de Windows est ouverte
    AttenteAccord,
    AccordRefuse,
    Progression,
    Annulation,
    Termine,
    /// Un pilote demande un redémarrage
    Redemarrage,
    Probleme(Probleme),
    DejaInstalle,
    /// Windows Installer est occupé par une autre installation
    AutreInstallation,
    ConfirmerDesinstallation,
    Desinstalle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Probleme {
    /// « Windows 10 » : nom affiché de la version trouvée
    WindowsTropAncien {
        version: String,
    },
    Processeur,
    ModeS,
    EspaceInsuffisant {
        lecteur: String,
        necessaire: u64,
        disponible: u64,
    },
    RedemarrageEnAttente,
    /// Retour en arrière fait : rien n'a été laissé (installation) ou rien n'a changé
    Interrompue {
        code: Option<String>,
    },
    /// La protection de Windows (intégrité de la mémoire, démarrage sécurisé) refuse un pilote
    PiloteRefuse {
        code: Option<String>,
    },
    /// Signature ou empreinte du paquet invalide
    FichierAbime,
    VersionPlusRecente,
    ProfilIncomplet,
    Operation {
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Etape {
    Preparation,
    MoteurImage,
    EcranVirtuel,
    Manettes,
    Reseau,
    Demarrage,
    Telechargement,
    Arret,
    Nettoyage,
}

/// Ce que l'utilisateur a choisi dans l'installateur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionInstallation {
    /// Installer, mettre à jour ou réparer selon le mode : demande l'autorisation de Windows
    Lancer,
    AccepterCertificat,
    Politique(bool),
    Reessayer,
    Annuler,
    Fermer,
    EnvoyerRapport,
    Redemarrer,
    PlusTard,
    Ouvrir,
    Reparer,
    /// Ouvre Accio PC sur l'association
    Associer,
    Desinstaller {
        garder_appareils: bool,
    },
}

/// Implémenté par le programme d'installation. Appelé dans le fil de l'interface.
pub trait MoteurInstallation: 'static {
    fn action(&self, action: ActionInstallation);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activation_discrete_et_priorite_a_la_mise_a_jour() {
        let mut app = crate::simulation::etat_base();
        app.licence.etat = "initiale".into();
        let activer = Commande::ActiverLicence(CodeLicence("valeur confidentielle".into()));
        assert!(!format!("{activer:?}").contains("valeur confidentielle"));
        assert!(!app.autorise(&Commande::NouveauCode));
        assert!(app.autorise(&Commande::EnvoyerRapport));
        assert!(app.autorise(&activer));
        app.maj.obligatoire = true;
        assert!(!app.autorise(&activer));
        assert!(app.autorise(&Commande::InstallerMaj));
    }

    #[test]
    fn reparation_exclue_pendant_une_session_ou_une_mise_a_jour() {
        let mut e = crate::simulation::etat_base();
        assert!(e.autorise(&Commande::Reparer));
        for etat in [
            EtatPc::Session,
            EtatPc::Reparation,
            EtatPc::Demarrage,
            EtatPc::Pause,
        ] {
            e.pc = etat;
            assert!(!e.autorise(&Commande::Reparer));
        }
        e.pc = EtatPc::Pret;
        e.session = Some("Tablette".into());
        assert!(!e.autorise(&Commande::Reparer));
        e.session = None;
        e.maj.etat = EtatMaj::Installation;
        assert!(!e.autorise(&Commande::Reparer));
    }

    #[test]
    fn modification_de_politique_exige_un_etat_connu_et_aucune_session() {
        let mut etat = crate::simulation::etat_base();
        let activer = Commande::Reglage(ReglageModifie::Protection(true));
        etat.pc = EtatPc::Pret;
        etat.reglages.protection = Some(false);
        assert!(etat.autorise(&activer));
        etat.pc = EtatPc::Session;
        assert!(!etat.autorise(&activer));
        etat.pc = EtatPc::Pret;
        etat.reglages.protection = None;
        assert!(!etat.autorise(&activer));
        etat.reglages.protection = Some(true);
        assert!(!etat.autorise(&activer));
        assert!(etat.autorise(&Commande::Reglage(ReglageModifie::Protection(false))));
    }

    #[test]
    fn mise_a_jour_imposee_bloque_la_fenetre_et_les_commandes_de_licone() {
        let mut etat = crate::simulation::etat_base();
        etat.maj.obligatoire = true;
        etat.maj.etat = EtatMaj::Disponible;
        assert!(!etat.autorise(&Commande::NouveauCode));
        assert!(!etat.autorise(&Commande::Reprendre));
        assert!(!etat.autorise(&Commande::Reglage(ReglageModifie::Protection(true))));
        assert!(etat.autorise(&Commande::InstallerMaj));
        etat.pc = EtatPc::Session;
        assert!(!etat.autorise(&Commande::InstallerMaj));
        assert!(etat.autorise(&Commande::TerminerSession));
        etat.pc = EtatPc::Pret;
        etat.maj.obligatoire = false;
        assert!(etat.autorise(&Commande::NouveauCode));
        etat.maj.etat = EtatMaj::Installation;
        assert!(!etat.autorise(&Commande::InstallerMaj));
        assert!(!etat.autorise(&Commande::RechercherMaj));
        assert!(!etat.autorise(&Commande::MettreEnPause));
        assert!(!etat.autorise(&Commande::Desinstaller));
        assert!(etat.autorise(&Commande::EnvoyerRapport));
    }
}
