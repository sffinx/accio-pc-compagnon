//! Fonctions du socle utilisables par la ligne de commande et la future application.
pub mod association;
#[cfg(windows)]
pub mod autonome;
#[cfg(windows)]
pub mod canal;
pub mod code_manuel;
#[cfg(windows)]
pub mod coeur;
pub mod collage;
pub mod config_moteur;
pub mod diagnostic;
#[cfg(windows)]
pub mod dossiers;
pub mod ecran_session;
#[cfg(windows)]
pub mod ecran_virtuel;
#[cfg(all(test, windows))]
mod endurance;
#[cfg(windows)]
pub mod icones;
pub mod identite;
pub mod installation;
#[cfg(windows)]
pub mod installation_windows;
pub mod journal;
#[cfg(windows)]
mod licence;
pub mod materiel;
pub mod mises_a_jour;
pub mod moteur;
#[cfg(windows)]
pub mod pare_feu;
pub mod ports;
#[cfg(windows)]
pub mod presse_papiers;
#[cfg(windows)]
pub mod processus;
pub mod proprietaires;
pub mod reseau;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub mod telemetrie;
