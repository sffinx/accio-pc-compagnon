//! Interface d'Accio PC : installateur, fenêtre principale, icône de notification.
//! Aucune logique métier ici : l'état arrive du moteur (voir `contrat`), l'interface l'affiche.
//! Reprise et décisions : `docs/interface.md`.

slint::include_modules!();

pub mod assistant;
#[cfg(windows)]
pub mod bureau;
pub mod contrat;
pub mod horloge;
#[cfg(windows)]
mod instance;
pub mod liaison;
#[cfg(windows)]
mod notification;
mod peinture;
#[cfg(windows)]
mod preferences;
#[cfg(windows)]
pub mod rapports;
pub mod rendu;
pub mod simulation;
#[cfg(windows)]
pub mod synchronisation;
pub mod systeme;
pub mod textes;
