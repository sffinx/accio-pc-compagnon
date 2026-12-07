use super::*;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const JETON: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ETAT: &str =
    r#"{"enabled":true,"armed":true,"pin":"4321","expires_in_secs":300,"paired_clients":0}"#;

#[test]
#[ignore = "moteur natif isolé dans la VM de laboratoire, dossier explicite requis"]
fn controle_du_moteur_reel_en_vm() {
    use rustls::pki_types::pem::PemObject;
    assert_eq!(
        std::env::var("COMPUTERNAME").as_deref(),
        Ok("ACCIO-ALPHA-T2")
    );
    let dossier = std::path::PathBuf::from(
        std::env::var_os("ACCIO_NATIVE_CONTROL_TEST_CONFIG").expect("configuration explicite"),
    );
    let port = std::env::var("ACCIO_NATIVE_CONTROL_TEST_PORT")
        .expect("port explicite")
        .parse()
        .expect("port valide");
    let certificat = CertificateDer::from_pem_file(dossier.join("native-cert.pem"))
        .expect("certificat du moteur isolé");
    let fichier =
        std::fs::read_to_string(dossier.join("mgmt-token")).expect("jeton du moteur isolé");
    let jeton = fichier
        .trim()
        .strip_prefix("PUNKTFUNK_MGMT_TOKEN=")
        .expect("format du jeton");
    let client = Natif::ouvrir(certificat.clone(), port, jeton).expect("contrôle natif");
    let avant = client.appairage().expect("état initial");
    assert!(avant.enabled && !avant.armed && avant.paired_clients == 0);
    assert!(client.appareils().expect("liste initiale").is_empty());
    let fenetre = client
        .ouvrir_appairage(&[0x5a; 32])
        .expect("association ciblée");
    let fermeture = client.fermer_appairage();
    assert!(fenetre.armed && fenetre.pin.is_some());
    fermeture.expect("annulation de la fenêtre de test");
    assert!(!client.appairage().expect("état final").armed);
    assert!(client.appareils().expect("liste finale").is_empty());
    let refus = Natif::ouvrir(certificat, port, &"0".repeat(64)).expect("témoin sans autorisation");
    assert!(
        refus
            .appairage()
            .err()
            .expect("accès refusé")
            .contains("identifiants refusés")
    );
}

struct Echange {
    route: String,
    corps: Option<serde_json::Value>,
    statut: u16,
    reponse: String,
}

/// Faux moteur TLS limité à la boucle locale ; chaque connexion expire après trois secondes.
fn serveur(
    echanges: Vec<Echange>,
    tls_refuse: bool,
) -> (CertificateDer<'static>, u16, thread::JoinHandle<()>) {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("certificat");
    let certificat = c.cert.der().clone();
    let cle = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(c.signing_key.serialize_der()));
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS")
            .with_no_client_auth()
            .with_single_cert(vec![certificat.clone()], cle)
            .expect("identité");
    let listener = TcpListener::bind("127.0.0.1:0").expect("écoute locale");
    let port = listener.local_addr().expect("port").port();
    listener.set_nonblocking(true).expect("attente bornée");
    let fil = thread::spawn(move || {
        for echange in echanges {
            let limite = Instant::now() + Duration::from_secs(5);
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < limite =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("connexion de test : {e}"),
                }
            };
            socket.set_nonblocking(false).expect("socket TLS bloquant");
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("délai lecture");
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .expect("délai écriture");
            let connexion = ServerConnection::new(Arc::new(config.clone())).expect("TLS serveur");
            let mut flux = BufReader::new(StreamOwned::new(connexion, socket));
            let mut ligne = String::new();
            let debut = flux.read_line(&mut ligne);
            if tls_refuse {
                assert!(debut.is_err() || debut.expect("lecture") == 0);
                return;
            }
            debut.expect("requête TLS");
            assert_eq!(ligne, format!("{} HTTP/1.1\r\n", echange.route));
            let mut longueur = 0;
            let mut autorise = false;
            loop {
                ligne.clear();
                assert!(flux.read_line(&mut ligne).expect("en-tête") > 0);
                if ligne == "\r\n" {
                    break;
                }
                if ligne == format!("Authorization: Bearer {JETON}\r\n") {
                    autorise = true;
                }
                if let Some(n) = ligne.strip_prefix("Content-Length: ") {
                    longueur = n.trim().parse::<usize>().expect("longueur");
                }
            }
            assert!(autorise);
            assert!(longueur < 4096);
            let mut corps = vec![0; longueur];
            flux.read_exact(&mut corps).expect("corps");
            if let Some(attendu) = echange.corps {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&corps).expect("JSON"),
                    attendu
                );
            } else {
                assert!(corps.is_empty());
            }
            let flux = flux.get_mut();
            write!(
                flux,
                "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                echange.statut,
                echange.reponse.len(),
                echange.reponse
            )
            .expect("réponse");
            flux.conn.send_close_notify();
            flux.flush().expect("fin TLS");
        }
    });
    (certificat, port, fil)
}

#[test]
fn controle_natif_epingle_et_appairage_cible() {
    let empreinte = [0x5a; 32];
    let id = hex(&empreinte);
    let exchanges = vec![
        Echange {
            route: "GET /api/v1/native/pair".into(),
            corps: None,
            statut: 200,
            reponse: ETAT.into(),
        },
        Echange {
            route: "POST /api/v1/native/pair/arm".into(),
            corps: Some(json!({"fingerprint":id,"ttl_secs":300})),
            statut: 200,
            reponse: ETAT.into(),
        },
        Echange {
            route: "GET /api/v1/native/clients".into(),
            corps: None,
            statut: 200,
            reponse:
                json!([{"name":"Téléphone","fingerprint":id,"grants":511,"expires_unix":null}])
                    .to_string(),
        },
        Echange {
            route: format!("DELETE /api/v1/native/clients/{id}"),
            corps: None,
            statut: 204,
            reponse: String::new(),
        },
        Echange {
            route: "DELETE /api/v1/native/pair".into(),
            corps: None,
            statut: 204,
            reponse: String::new(),
        },
    ];
    let (cert, port, fil) = serveur(exchanges, false);
    let client = Natif::ouvrir(cert.clone(), port, JETON).expect("client");
    assert_eq!(
        client.empreinte().as_slice(),
        ring::digest::digest(&ring::digest::SHA256, &cert).as_ref()
    );
    assert!(client.appairage().expect("état").enabled);
    let fenetre = client
        .ouvrir_appairage(&empreinte)
        .expect("association ciblée");
    assert!(fenetre.armed);
    assert_eq!(fenetre.pin.as_deref(), Some("4321"));
    let appareils = client.appareils().expect("appareils");
    assert_eq!(appareils[0].name, "Téléphone");
    assert_eq!(appareils[0].fingerprint, id);
    client.retirer(&empreinte).expect("révocation");
    client.fermer_appairage().expect("fermeture");
    fil.join().expect("serveur");
}

#[test]
fn certificat_different_refuse_avant_envoi_du_jeton() {
    let (cert, port, fil) = serveur(
        vec![Echange {
            route: String::new(),
            corps: None,
            statut: 200,
            reponse: String::new(),
        }],
        true,
    );
    let autre =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("autre identité");
    assert_ne!(cert, *autre.cert.der());
    let client = Natif::ouvrir(autre.cert.der().clone(), port, JETON).expect("client");
    assert!(client.appairage().is_err());
    fil.join().expect("serveur");
}

#[test]
fn refus_administratif_remonte_sans_repli() {
    let (cert, port, fil) = serveur(
        vec![Echange {
            route: "GET /api/v1/native/pair".into(),
            corps: None,
            statut: 401,
            reponse: "{}".into(),
        }],
        false,
    );
    let client = Natif::ouvrir(cert, port, JETON).expect("client");
    assert!(
        client
            .appairage()
            .err()
            .expect("refus")
            .contains("identifiants refusés")
    );
    fil.join().expect("serveur");
}

#[test]
fn jeton_invalide_refuse_sans_reseau() {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("certificat");
    for token in [
        String::new(),
        "a".repeat(63),
        "z".repeat(64),
        format!("{}\r\nX: test", "a".repeat(64)),
    ] {
        assert!(Natif::ouvrir(c.cert.der().clone(), 1234, &token).is_err());
    }
    assert!(Natif::ouvrir(c.cert.der().clone(), 0, JETON).is_err());
}
