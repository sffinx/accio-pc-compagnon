//! Adaptateurs Windows du moteur d'installation, sans interface ni API de magasin.
pub mod appli;
mod certificat_alpha;
pub mod dossiers;
pub mod essai;
pub mod fichiers;
pub mod maintenance;
pub mod pare_feu;
pub mod pilote_ecran;
pub mod pilote_manette;
pub(crate) mod politique;
pub use politique::mode_sac;
pub mod profil;
mod reprise;
pub mod service;
pub mod signature;
pub mod socle;
mod tache;
