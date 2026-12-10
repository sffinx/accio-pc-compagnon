//! Échanges TLS des canaux d'Accio PC : TLS 1.3 et échange de clés hybride, sans repli.
//!
//! Sur un canal dont Accio PC tient les deux bouts, seuls deux groupes de la RFC 10024 sont
//! offerts et acceptés, tous deux hybrides (une courbe classique et ML-KEM, FIPS 203) :
//!
//! 1. X25519MLKEM768, préféré : le plus répandu (navigateurs, AWS-LC, OpenSSL 3.5+, BoringSSL,
//!    systèmes d'Apple et d'Android récents) et le plus léger (1 216 octets envoyés par le
//!    client, 1 120 par le serveur). ML-KEM-768 est le jeu de paramètres recommandé par défaut
//!    par le NIST (SP 800-227), catégorie 3.
//! 2. SecP256r1MLKEM768, pour les piles limitées aux courbes approuvées par le FIPS.
//!
//! Un pair qui n'en propose aucun est refusé pendant la poignée de main (alerte TLS
//! `handshake_failure`) : aucun échange classique, aucun retour à TLS 1.2. Un enregistrement du
//! trafic reste secret tant que l'une des deux moitiés tient (X25519 ou ML-KEM).

use std::sync::Arc;

use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::{self, kx_group};
use rustls::{NamedGroup, ProtocolVersion, SupportedProtocolVersion};

/// Versions admises : TLS 1.3 seulement (les groupes hybrides n'existent pas en TLS 1.2)
pub static VERSIONS: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13];

/// Groupes hybrides admis, dans l'ordre de préférence
pub const GROUPES: [NamedGroup; 2] = [NamedGroup::X25519MLKEM768, NamedGroup::secp256r1MLKEM768];

/// Fournisseur aws-lc-rs réduit aux groupes hybrides de [`GROUPES`]
pub fn fournisseur() -> CryptoProvider {
    let mut fournisseur = aws_lc_rs::default_provider();
    fournisseur.kx_groups = vec![kx_group::X25519MLKEM768, kx_group::SECP256R1MLKEM768];
    fournisseur
}

/// [`fournisseur`] partagé, prêt pour `builder_with_provider`
pub fn fournisseur_partage() -> Arc<CryptoProvider> {
    Arc::new(fournisseur())
}

/// Vrai si le groupe négocié est l'un des groupes hybrides admis
pub fn hybride(groupe: NamedGroup) -> bool {
    GROUPES.contains(&groupe)
}

/// Contrôle après la poignée de main, en défense en profondeur : TLS 1.3 et groupe hybride.
/// `groupe` et `version` : ceux de la connexion (`negotiated_key_exchange_group`,
/// `protocol_version`).
pub fn verifier_connexion(
    groupe: Option<NamedGroup>,
    version: Option<ProtocolVersion>,
) -> Result<(), String> {
    match (groupe, version) {
        (Some(g), Some(ProtocolVersion::TLSv1_3)) if hybride(g) => Ok(()),
        (g, v) => Err(format!(
            "échange de clés non hybride refusé (groupe {g:?}, version {v:?})"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, ServerConfig, ServerConnection};

    /// Certificat auto-signé P-256 éphémère : la confiance n'est pas l'objet de ces tests.
    fn identite() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let cle = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["accio-pc".into()])
            .unwrap()
            .self_signed(&cle)
            .unwrap();
        (
            cert.der().clone(),
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cle.serialize_der())),
        )
    }

    fn serveur(fournisseur: CryptoProvider) -> Arc<ServerConfig> {
        let (cert, cle) = identite();
        Arc::new(
            ServerConfig::builder_with_provider(Arc::new(fournisseur))
                .with_protocol_versions(VERSIONS)
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], cle)
                .unwrap(),
        )
    }

    #[derive(Debug)]
    struct SansVerification(Arc<CryptoProvider>);

    impl rustls::client::danger::ServerCertVerifier for SansVerification {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(
                m,
                c,
                d,
                &self.0.signature_verification_algorithms,
            )
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                m,
                c,
                d,
                &self.0.signature_verification_algorithms,
            )
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    fn client(
        fournisseur: CryptoProvider,
        versions: &[&'static SupportedProtocolVersion],
    ) -> Arc<ClientConfig> {
        let f = Arc::new(fournisseur);
        Arc::new(
            ClientConfig::builder_with_provider(f.clone())
                .with_protocol_versions(versions)
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(SansVerification(f)))
                .with_no_client_auth(),
        )
    }

    /// Poignée de main en mémoire ; rend le groupe négocié ou l'erreur
    fn poignee(
        c: Arc<ClientConfig>,
        s: Arc<ServerConfig>,
    ) -> Result<(NamedGroup, ProtocolVersion), rustls::Error> {
        let mut client =
            ClientConnection::new(c, ServerName::try_from("accio-pc").unwrap()).unwrap();
        let mut serveur = ServerConnection::new(s).unwrap();
        for _ in 0..10 {
            let mut fil = Vec::new();
            while client.wants_write() {
                client.write_tls(&mut fil).unwrap();
            }
            let mut lu = &fil[..];
            while !lu.is_empty() {
                serveur.read_tls(&mut lu).unwrap();
                serveur.process_new_packets()?;
            }
            let mut fil = Vec::new();
            while serveur.wants_write() {
                serveur.write_tls(&mut fil).unwrap();
            }
            let mut lu = &fil[..];
            while !lu.is_empty() {
                client.read_tls(&mut lu).unwrap();
                client.process_new_packets()?;
            }
            if !client.is_handshaking() && !serveur.is_handshaking() {
                let g = serveur.negotiated_key_exchange_group().unwrap().name();
                assert_eq!(client.negotiated_key_exchange_group().unwrap().name(), g);
                return Ok((g, serveur.protocol_version().unwrap()));
            }
        }
        panic!("poignée de main sans fin");
    }

    /// Fournisseur limité à `groupes`, pris parmi tous ceux d'aws-lc-rs
    fn classique(groupes: &[NamedGroup]) -> CryptoProvider {
        let mut f = aws_lc_rs::default_provider();
        f.kx_groups = aws_lc_rs::ALL_KX_GROUPS
            .iter()
            .copied()
            .filter(|g| groupes.contains(&g.name()))
            .collect();
        assert_eq!(f.kx_groups.len(), groupes.len());
        f
    }

    #[test]
    fn deux_pairs_accio_negocient_x25519mlkem768_en_tls13() {
        let (g, v) = poignee(client(fournisseur(), VERSIONS), serveur(fournisseur())).unwrap();
        assert_eq!(g, NamedGroup::X25519MLKEM768);
        assert_eq!(v, ProtocolVersion::TLSv1_3);
        assert!(verifier_connexion(Some(g), Some(v)).is_ok());
    }

    #[test]
    fn un_client_courant_obtient_l_hybride() {
        // Client aux réglages par défaut de rustls (X25519MLKEM768 en tête, puis classiques)
        let (g, _) = poignee(
            client(aws_lc_rs::default_provider(), VERSIONS),
            serveur(fournisseur()),
        )
        .unwrap();
        assert_eq!(g, NamedGroup::X25519MLKEM768);
    }

    #[test]
    fn la_variante_p256_est_acceptee() {
        let (g, _) = poignee(
            client(classique(&[NamedGroup::secp256r1MLKEM768]), VERSIONS),
            serveur(fournisseur()),
        )
        .unwrap();
        assert_eq!(g, NamedGroup::secp256r1MLKEM768);
    }

    #[test]
    fn un_client_classique_est_refuse_sans_repli() {
        for groupes in [
            &[NamedGroup::X25519][..],
            &[NamedGroup::secp256r1],
            &[NamedGroup::secp384r1],
            &[
                NamedGroup::X25519,
                NamedGroup::secp256r1,
                NamedGroup::secp384r1,
            ],
        ] {
            let r = poignee(client(classique(groupes), VERSIONS), serveur(fournisseur()));
            assert!(r.is_err(), "{groupes:?} accepté");
        }
    }

    #[test]
    fn un_serveur_classique_est_refuse_par_le_client() {
        let r = poignee(
            client(fournisseur(), VERSIONS),
            serveur(classique(&[NamedGroup::X25519, NamedGroup::secp256r1])),
        );
        assert!(r.is_err());
    }

    #[test]
    fn ml_kem_seul_n_est_pas_admis() {
        // ML-KEM sans courbe classique : pas d'hybride, refusé
        let r = poignee(
            client(classique(&[NamedGroup::MLKEM768]), VERSIONS),
            serveur(fournisseur()),
        );
        assert!(r.is_err());
        assert!(!hybride(NamedGroup::MLKEM768));
        assert!(!hybride(NamedGroup::X25519));
    }

    #[test]
    fn controle_apres_poignee() {
        assert!(
            verifier_connexion(
                Some(NamedGroup::X25519MLKEM768),
                Some(ProtocolVersion::TLSv1_2)
            )
            .is_err()
        );
        assert!(verifier_connexion(None, Some(ProtocolVersion::TLSv1_3)).is_err());
        assert!(
            verifier_connexion(Some(NamedGroup::X25519), Some(ProtocolVersion::TLSv1_3)).is_err()
        );
    }
}
