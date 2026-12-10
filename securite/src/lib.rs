//! Cryptographie commune d'Accio PC, indépendante du système.
//!
//! Tout ce qui doit se comporter de la même façon sur l'hôte (Windows, puis macOS et Linux) et
//! sur les clients (iOS, puis Android et PC à PC) vit ici, sans appel au système :
//!
//! - [`publication`] : signature hybride des mises à jour, Ed25519 et ML-DSA-87 exigées toutes
//!   les deux.
//! - [`tls`] : TLS 1.3 et échange de clés hybride imposés sur les canaux d'Accio PC, sans repli.
//! - [`association`] : association v3, secret du QR code jamais en clair (Argon2id puis
//!   HMAC-SHA-256 sur l'exportateur TLS).
//! - [`preuve`] : preuve ML-DSA-87 liée à une connexion TLS, qui rend hybride l'authentification
//!   d'un canal déjà épinglé par une clé classique.
//! - [`proprietaire`] : clé ML-DSA-87 du propriétaire, pour retrouver ses PC sans QR code et
//!   retirer un téléphone perdu.
//!
//! Règles : algorithmes normalisés seulement (FIPS 203 ML-KEM, FIPS 204 ML-DSA, RFC 8032 Ed25519,
//! RFC 10024 pour les échanges hybrides de TLS 1.3, RFC 9106 Argon2id, RFC 5869 HKDF), bibliothèque aws-lc-rs. Aucune
//! cryptographie expérimentale. Pas de `unwrap()` hors des tests.

#![forbid(unsafe_code)]

pub mod association;
pub mod preuve;
pub mod proprietaire;
pub mod publication;
pub mod tls;
