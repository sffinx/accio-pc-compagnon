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
fn association_native_lie_le_nom_et_le_certificat_prouve() {
    let jeton = "ABCDEFGHIJKLMNOP";
    let fp = "42".repeat(32);
    let demande = json!({"id":0,"name":jeton,"fingerprint":fp,"source":"lan",
        "relayed":false,"unfamiliar_origin":false,"origin":null});
    let (cert, port, fil) = serveur(
        vec![
            Echange {
                route: "GET /api/v1/native/pending".into(),
                corps: None,
                statut: 200,
                reponse: json!([demande]).to_string(),
            },
            Echange {
                route: "POST /api/v1/native/pending/0/approve".into(),
                corps: Some(json!({"name":"iPhone","expected_fingerprint":fp,
                "expected_name":jeton,"grants":511})),
                statut: 200,
                reponse: json!({"name":"iPhone","fingerprint":fp,"credential":fp,
                "grants":511,"expires_unix":null})
                .to_string(),
            },
        ],
        false,
    );
    let natif = Natif::ouvrir(cert, port, JETON).unwrap();
    assert_eq!(
        natif
            .approuver_demande(jeton, &[0x42; 32], "iPhone")
            .unwrap(),
        Some(fp)
    );
    fil.join().unwrap();
}

#[test]
fn association_native_refuse_les_demandes_ambigues_relayees_ou_d_un_autre_appareil() {
    let jeton = "ABCDEFGHIJKLMNOP";
    let demande = json!({"id":7,"name":jeton,"fingerprint":"42".repeat(32),
        "source":"lan","relayed":false,"unfamiliar_origin":false,"origin":null});
    let mut cas = vec![json!([demande.clone(), demande.clone()])];
    for (cle, valeur) in [
        ("source", json!("wan")),
        ("relayed", json!(true)),
        ("unfamiliar_origin", json!(true)),
        ("origin", json!("https://example.invalid")),
        ("fingerprint", json!("bad")),
        // Le nom a pu être observé : la demande d'un autre appareil au même nom arrête tout
        ("fingerprint", json!("43".repeat(32))),
    ] {
        let mut d = demande.clone();
        d[cle] = valeur;
        cas.push(json!([d]));
    }
    for demandes in cas {
        let (cert, port, fil) = serveur(
            vec![Echange {
                route: "GET /api/v1/native/pending".into(),
                corps: None,
                statut: 200,
                reponse: demandes.to_string(),
            }],
            false,
        );
        assert!(
            Natif::ouvrir(cert, port, JETON)
                .unwrap()
                .approuver_demande(jeton, &[0x42; 32], "iPhone")
                .is_err()
        );
        fil.join().unwrap();
    }
    let mut autre = demande;
    autre["name"] = json!("AUTRE");
    let (cert, port, fil) = serveur(
        vec![Echange {
            route: "GET /api/v1/native/pending".into(),
            corps: None,
            statut: 200,
            reponse: json!([autre]).to_string(),
        }],
        false,
    );
    assert_eq!(
        Natif::ouvrir(cert, port, JETON)
            .unwrap()
            .approuver_demande(jeton, &[0x42; 32], "iPhone")
            .unwrap(),
        None
    );
    fil.join().unwrap();
}

#[test]
#[ignore = "moteur natif isolé dans la VM de laboratoire, dossier explicite requis"]
fn controle_du_moteur_reel_en_vm() {
    assert_eq!(
        std::env::var("COMPUTERNAME").as_deref(),
        Ok("ACCIO-ALPHA-T2")
    );
    controle_du_moteur_reel();
}

#[test]
#[ignore = "moteur intégré isolé et écran existant, activation explicite requise"]
fn flux_du_moteur_reel_sur_hote() {
    assert_eq!(std::env::var("ACCIO_NATIVE_HOST_TEST").as_deref(), Ok("1"));
    assert!(std::env::var_os("ACCIO_NATIVE_STREAM_TEST_EXE").is_some());
    controle_du_moteur_reel();
}

fn controle_du_moteur_reel() {
    use rustls::pki_types::pem::PemObject;
    let dossier = std::path::PathBuf::from(
        std::env::var_os("ACCIO_NATIVE_CONTROL_TEST_CONFIG").expect("configuration explicite"),
    );
    let port = std::env::var("ACCIO_NATIVE_CONTROL_TEST_PORT")
        .expect("port explicite")
        .parse()
        .expect("port valide");
    let certificat = match std::env::var("ACCIO_NATIVE_CONTROL_TEST_IDENTITY").as_deref() {
        Ok("pem") => CertificateDer::from_pem_file(dossier.join("native-cert.pem"))
            .expect("certificat du moteur isolé"),
        #[cfg(windows)]
        Ok("dpapi") => {
            crate::identite::dechiffrer_natif(
                &std::fs::read(dossier.join(crate::identite::FICHIER_NATIF))
                    .expect("conteneur isolé"),
            )
            .expect("identité DPAPI du moteur isolé")
            .certificat
        }
        _ => panic!("format d’identité du laboratoire explicite requis : pem ou dpapi"),
    };
    let fichier =
        std::fs::read_to_string(dossier.join("mgmt-token")).expect("jeton du moteur isolé");
    let jeton = fichier
        .trim()
        .strip_prefix("PUNKTFUNK_MGMT_TOKEN=")
        .expect("format du jeton");
    let client = Arc::new(Natif::ouvrir(certificat.clone(), port, jeton).expect("contrôle natif"));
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
    if let Some(executable) = std::env::var_os("ACCIO_NATIVE_STREAM_TEST_EXE") {
        verifier_flux_reel(&client, executable, &dossier);
    }
}

/// Le client C reçoit ses secrets par stdin ; sa durée et sa révocation sont bornées.
fn verifier_flux_reel(
    client: &Arc<Natif>,
    executable: std::ffi::OsString,
    dossier: &std::path::Path,
) {
    use std::process::{Command, Stdio};
    let identite = rcgen::generate_simple_self_signed(vec!["accio-test".into()])
        .expect("identité de laboratoire");
    let empreinte: [u8; 32] =
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, identite.cert.der().as_ref())
            .as_ref()
            .try_into()
            .expect("SHA256");
    let association = client
        .ouvrir_appairage(&empreinte)
        .expect("association du client C");
    let certificat = identite.cert.pem();
    let cle = identite.signing_key.serialize_pem();
    let mut enfant = Command::new(executable)
        .stdin(Stdio::piped())
        .spawn()
        .expect("client natif de laboratoire");
    let mut revoque = false;
    let resultat = (|| -> Result<(), String> {
        let mut entree = enfant.stdin.take().ok_or("entrée du client absente")?;
        writeln!(
            entree,
            "{} 53202 {} {} {}",
            hex(client.empreinte()),
            association.pin.as_deref().ok_or("code absent")?,
            certificat.len(),
            cle.len()
        )
        .map_err(|e| e.to_string())?;
        entree
            .write_all(certificat.as_bytes())
            .map_err(|e| e.to_string())?;
        entree
            .write_all(cle.as_bytes())
            .map_err(|e| e.to_string())?;
        drop(entree);
        let limite = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(statut) = enfant.try_wait().map_err(|e| e.to_string())? {
                if !statut.success() {
                    return Err(format!("client natif : {statut}"));
                }
                break;
            }
            if Instant::now() >= limite {
                return Err("délai du client natif dépassé".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        let appareils = client.appareils()?;
        if !appareils
            .iter()
            .any(|a| a.fingerprint.eq_ignore_ascii_case(&hex(&empreinte)))
        {
            return Err("client associé absent du moteur".into());
        }
        #[cfg(windows)]
        {
            verifier_canal_apres_flux(client, dossier, &identite, &empreinte);
            revoque = true;
        }
        Ok(())
    })();
    let _ = enfant.kill();
    let _ = enfant.wait();
    let fermeture = client.fermer_appairage();
    let retrait = if revoque {
        Ok(())
    } else {
        client.retirer(&empreinte)
    };
    resultat.expect("flux natif complet");
    fermeture.expect("fermeture de l’association");
    retrait.expect("révocation du client C");
    assert!(
        client
            .appareils()
            .expect("liste après révocation")
            .is_empty()
    );
}

/// Même identité et même liste réelle que le flux natif, sans toucher à l’affichage.
#[cfg(windows)]
fn verifier_canal_apres_flux(
    moteur: &Arc<Natif>,
    dossier: &std::path::Path,
    telephone: &rcgen::CertifiedKey<rcgen::KeyPair>,
    empreinte: &[u8; 32],
) {
    use crate::collage::{Evenements, Hote, HoteService, Serveur, client};
    let coeur = crate::coeur::Coeur::nouveau(
        crate::coeur::Config {
            racine: dossier.into(),
            journal: dossier.join("canal-test.log"),
            moteur: dossier.into(),
            identifiants: None,
            base: 53193,
            reseau: false,
            essai: false,
            autonome: true,
            moteur_natif: true,
        },
        Box::new(ServiceEssai),
    );
    let hote = Arc::new(
        HoteService::nouveau_natif(
            coeur,
            crate::presse_papiers::Agent::local(),
            dossier.into(),
            moteur.clone(),
            53202,
        )
        .expect("canal du moteur réel"),
    );
    let certificat = hote
        .identite()
        .expect("identité DPAPI réelle")
        .certificat
        .clone();
    let serveur = Serveur::demarrer(
        hote,
        Arc::new(Evenements::default()),
        "127.0.0.1:0".parse().unwrap(),
    )
    .expect("écoute du canal réel");
    let cle = || {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            telephone.signing_key.serialize_der(),
        ))
    };
    let mut flux = client::connecter(
        serveur.adresse(),
        certificat.clone(),
        telephone.cert.der().clone(),
        cle(),
    )
    .expect("client natif reconnu sur ACCIO1");
    client::envoyer(
        &mut flux,
        b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":1}\n",
    )
    .unwrap();
    let bonjour: serde_json::Value =
        serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
    assert_eq!(bonjour["type"], "bonjour");
    let etat: serde_json::Value = serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
    assert_eq!(
        etat["diffusion"],
        json!({"moteur":"natif","protocole":1,"port":53202,"empreinte":hex(moteur.empreinte())})
    );
    drop(flux);
    moteur.retirer(empreinte).expect("révocation réelle");
    let refuse = match client::connecter(
        serveur.adresse(),
        certificat,
        telephone.cert.der().clone(),
        cle(),
    ) {
        Err(_) => true,
        Ok(mut flux) => {
            let _ = client::envoyer(&mut flux, b"ACCIO1\n");
            client::ligne(&mut flux).is_err()
        }
    };
    assert!(refuse, "client révoqué encore accepté par ACCIO1");
    serveur.arreter();
    println!("Canal ACCIO1 réel : identité DPAPI, état natif et révocation validés.");
}

#[cfg(windows)]
struct ServiceEssai;
#[cfg(windows)]
impl crate::coeur::Service for ServiceEssai {
    fn relever_ecran(&self) -> Result<(), String> {
        Ok(())
    }
    fn relancer_moteur(&self) {
        panic!("aucune relance dans cet essai");
    }
    fn journal(&self, _: &str) {}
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
    serveur_identite(echanges, tls_refuse, &c)
}

fn serveur_identite(
    echanges: Vec<Echange>,
    tls_refuse: bool,
    c: &rcgen::CertifiedKey<rcgen::KeyPair>,
) -> (CertificateDer<'static>, u16, thread::JoinHandle<()>) {
    serveur_identite_avant_reponse(echanges, tls_refuse, c, None)
}

fn serveur_identite_avant_reponse(
    echanges: Vec<Echange>,
    tls_refuse: bool,
    c: &rcgen::CertifiedKey<rcgen::KeyPair>,
    mut avant: Option<Box<dyn FnOnce() + Send>>,
) -> (CertificateDer<'static>, u16, thread::JoinHandle<()>) {
    let certificat = c.cert.der().clone();
    let cle = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(c.signing_key.serialize_der()));
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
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
            if let Some(attendre) = avant.take() {
                attendre();
            }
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
                json!([{"name":"Téléphone","fingerprint":id,"credential":id,"grants":511,"expires_unix":null}])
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
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &cert).as_ref()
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
fn autorisation_suit_rotation_expiration_et_droits() {
    let c = rcgen::generate_simple_self_signed(vec!["client".into()]).expect("identité");
    let der = c.cert.der();
    let fp = hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der)
        .as_ref()
        .try_into()
        .unwrap());
    let appareil = |credential: &str, next: Option<&str>, grants, fin| -> Appareil {
        serde_json::from_value(json!({"name":"Téléphone","fingerprint":fp,
            "credential":credential,"next_credential":next,"grants":grants,"expires_unix":fin}))
        .expect("appareil")
    };
    assert_eq!(
        appareil_autorise(&[appareil(&fp, None, Some(511), None)], der, 100).unwrap(),
        Some("Téléphone".into())
    );
    assert_eq!(
        appareil_autorise(&[appareil(&fp.to_uppercase(), None, None, None)], der, 100).unwrap(),
        Some("Téléphone".into())
    );
    let nouvelle = "22".repeat(32);
    // L’ancien identifiant reste dans fingerprint après rotation, mais ne prouve plus rien.
    assert_eq!(
        appareil_autorise(&[appareil(&nouvelle, None, Some(511), None)], der, 100).unwrap(),
        None
    );
    assert_eq!(
        appareil_autorise(&[appareil(&nouvelle, Some(&fp), Some(511), None)], der, 100).unwrap(),
        Some("Téléphone".into())
    );
    for droits in [0, 1, 0xff, 0x3f, 0x7f, 0x3ff] {
        assert_eq!(
            appareil_autorise(&[appareil(&fp, None, Some(droits), None)], der, 100).unwrap(),
            None
        );
    }
    assert_eq!(
        appareil_autorise(&[appareil(&fp, None, None, Some(100))], der, 100).unwrap(),
        None
    );
    assert!(
        appareil_autorise(&[appareil(&fp, None, None, Some(101))], der, 100)
            .unwrap()
            .is_some()
    );
    assert_eq!(appareil_autorise(&[], der, 100).unwrap(), None);
    assert!(appareil_autorise(&[appareil("", None, None, None)], der, 100).is_err());
    assert!(
        appareil_autorise(
            &[
                appareil(&fp, None, None, None),
                appareil(&fp, None, None, None)
            ],
            der,
            100
        )
        .is_err()
    );
    // Passé à ML-DSA-87 : la clé classique reste reconnue sur le canal seulement, qui exige
    // alors la preuve hybride de la clé confirmée.
    let pq = |credential: &str, next: Option<&str>, algo: &str| -> Appareil {
        serde_json::from_value(json!({"name":"Téléphone","fingerprint":fp,
            "credential":credential,"next_credential":next,"key_algorithm":algo}))
        .expect("appareil")
    };
    let mldsa = "33".repeat(32);
    assert_eq!(
        appareil_canal_dans(&[pq(&mldsa, None, "mldsa87")], der, 100).unwrap(),
        Some(("Téléphone".into(), IdentitePq::Confirmee([0x33; 32])))
    );
    assert_eq!(
        appareil_par_identifiant_session(&[pq(&mldsa, None, "mldsa87")], &fp, 100).unwrap(),
        Some("Téléphone".into())
    );
    assert_eq!(
        appareil_par_identifiant_session(&[pq(&mldsa, None, "mldsa87")], &mldsa, 100).unwrap(),
        None
    );
    let mut reserve = pq(&mldsa, None, "mldsa87");
    reserve.grants = Some(0x1fe);
    assert_eq!(
        appareil_par_identifiant_session(&[reserve], &fp, 100).unwrap(),
        None
    );
    let mut expire = pq(&mldsa, None, "mldsa87");
    expire.expires_unix = Some(100);
    assert_eq!(
        appareil_par_identifiant_session(&[expire], &fp, 100).unwrap(),
        None
    );
    assert!(
        appareil_par_identifiant_session(
            &[pq(&mldsa, None, "mldsa87"), pq(&mldsa, None, "mldsa87")],
            &fp,
            100
        )
        .is_err()
    );
    assert_eq!(
        appareil_canal_dans(&[pq(&fp, Some(&mldsa), "p256")], der, 100).unwrap(),
        Some(("Téléphone".into(), IdentitePq::EnAttente([0x33; 32])))
    );
    assert_eq!(
        appareil_canal_dans(&[pq(&fp, None, "p256")], der, 100).unwrap(),
        Some(("Téléphone".into(), IdentitePq::Aucune))
    );
    // Rotation vers une autre clé classique : l'ancienne ne prouve plus rien, même au canal.
    assert_eq!(
        appareil_canal_dans(&[pq(&mldsa, None, "p384")], der, 100).unwrap(),
        None
    );
    // Un ancien moteur qui ne fournit pas les clés actuelles ne peut pas autoriser le canal.
    assert!(
        serde_json::from_value::<Appareil>(json!({"name":"Téléphone","fingerprint":fp})).is_err()
    );
}

#[test]
fn autorisation_relit_le_moteur_sans_cache_apres_revocation() {
    let c = rcgen::generate_simple_self_signed(vec!["client".into()]).expect("identité");
    let der = c.cert.der();
    let fp = hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der)
        .as_ref()
        .try_into()
        .unwrap());
    let reponses = [
        json!([{"name":"Téléphone","fingerprint":fp,"credential":fp}]),
        json!([]),
    ];
    let (cert, port, fil) = serveur(
        reponses
            .into_iter()
            .map(|r| Echange {
                route: "GET /api/v1/native/clients".into(),
                corps: None,
                statut: 200,
                reponse: r.to_string(),
            })
            .collect(),
        false,
    );
    let moteur = Natif::ouvrir(cert, port, JETON).expect("moteur");
    assert_eq!(moteur.appareil(der).unwrap(), Some("Téléphone".into()));
    assert_eq!(moteur.appareil(der).unwrap(), None);
    fil.join().expect("serveur");
}

#[test]
#[cfg(windows)]
fn canal_natif_dpapi_tls_mutuel_et_revocation() {
    verifier_canal_identite(false);
}

#[test]
#[cfg(windows)]
fn canal_natif_conserve_epinglage_historique_et_annonce_nouvelle_identite() {
    verifier_canal_identite(true);
}

#[cfg(windows)]
fn verifier_canal_identite(historique: bool) {
    use crate::collage::{Evenements, Hote, HoteService, Serveur, client};
    let pc = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let tel = rcgen::generate_simple_self_signed(vec!["client".into()]).unwrap();
    let fp = hex(
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, tel.cert.der())
            .as_ref()
            .try_into()
            .unwrap(),
    );
    let connu = json!([{"name":"Téléphone","fingerprint":fp,"credential":fp}]);
    let reponses = [connu.clone(), connu, json!([])];
    let (cert, port, fil) = serveur_identite(
        reponses
            .into_iter()
            .map(|r| Echange {
                route: "GET /api/v1/native/clients".into(),
                corps: None,
                statut: 200,
                reponse: r.to_string(),
            })
            .collect(),
        false,
        &pc,
    );
    let moteur = Arc::new(Natif::ouvrir(cert.clone(), port, JETON).unwrap());
    let dossier =
        std::env::temp_dir().join(format!("accio-canal-natif-{}-{port}", std::process::id()));
    std::fs::create_dir(&dossier).unwrap();
    let (pq_cert, pq_cle) = identite_mldsa();
    let clair = json!({"version":1,"identity":{"cert_pem":pc.cert.pem(),
        "key_pem":pc.signing_key.serialize_pem(),
        "mldsa_cert_pem":pq_cert, "mldsa_key_pem":pq_cle}})
    .to_string();
    let chiffre =
        crate::config_moteur::chiffrer_machine(clair.as_bytes(), crate::identite::ENTROPIE_NATIVE)
            .unwrap();
    std::fs::write(dossier.join(crate::identite::FICHIER_NATIF), &chiffre).unwrap();
    let coeur = crate::coeur::Coeur::nouveau(
        crate::coeur::Config {
            racine: dossier.clone(),
            journal: dossier.join("service.log"),
            moteur: dossier.clone(),
            identifiants: None,
            base: 48989,
            reseau: false,
            essai: false,
            autonome: true,
            moteur_natif: true,
        },
        Box::new(ServiceEssai),
    );
    let mut hote = HoteService::nouveau_natif(
        coeur,
        crate::presse_papiers::Agent::local(),
        dossier.clone(),
        moteur.clone(),
        48998,
    )
    .unwrap();
    let ancien_dossier = dossier.join("historique");
    let certificat_canal = if historique {
        let ancien = rcgen::generate_simple_self_signed(vec!["ancien-pc".into()]).unwrap();
        std::fs::create_dir(&ancien_dossier).unwrap();
        ecrire_identite_historique(&ancien_dossier, &ancien);
        let empreinte = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, ancien.cert.der());
        hote = hote
            .conserver_identite_historique(
                ancien_dossier.clone(),
                empreinte.as_ref().try_into().unwrap(),
            )
            .unwrap();
        assert_ne!(ancien.cert.der(), &cert);
        ancien.cert.der().clone()
    } else {
        cert.clone()
    };
    let hote = Arc::new(hote);
    assert_eq!(hote.identite().unwrap().certificat, certificat_canal);
    let serveur = Serveur::demarrer(
        hote.clone(),
        Arc::new(Evenements::default()),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let cle = || PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(tel.signing_key.serialize_der()));
    let mut flux = client::connecter(
        serveur.adresse(),
        certificat_canal.clone(),
        tel.cert.der().clone(),
        cle(),
    )
    .unwrap();
    // Même bonjour que l’appli ; le cœur autonome ne lit ni ne modifie l’affichage réel.
    client::envoyer(
        &mut flux,
        b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":1}\n",
    )
    .unwrap();
    let reponse: serde_json::Value =
        serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
    assert_eq!(reponse["type"], "bonjour");
    assert_eq!(reponse["appareil"], "Téléphone");
    let etat: serde_json::Value = serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
    assert_eq!(etat["type"], "pc.etat");
    assert_eq!(
        etat["diffusion"],
        json!({"moteur":"natif","protocole":1,"port":48998,"empreinte":hex(moteur.empreinte())})
    );
    client::envoyer(&mut flux, b"{\"type\":\"ping\",\"id\":42}\n").unwrap();
    let pong: serde_json::Value = serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["id"], 42);
    drop(flux);
    let refuse = match client::connecter(
        serveur.adresse(),
        certificat_canal,
        tel.cert.der().clone(),
        cle(),
    ) {
        Err(_) => true,
        Ok(mut flux) => {
            let _ = client::envoyer(&mut flux, b"ACCIO1\n");
            client::ligne(&mut flux).is_err()
        }
    };
    assert!(
        refuse,
        "un certificat révoqué ne doit plus entrer sur le canal"
    );
    serveur.arreter();
    fil.join().unwrap();
    // Un remplacement de fichier ne change jamais silencieusement le certificat épinglé.
    let (pq_cert, pq_cle) = identite_mldsa();
    let autre = json!({"version":1,"identity":{"cert_pem":tel.cert.pem(),
        "key_pem":tel.signing_key.serialize_pem(),
        "mldsa_cert_pem":pq_cert, "mldsa_key_pem":pq_cle}})
    .to_string();
    let chiffre =
        crate::config_moteur::chiffrer_machine(autre.as_bytes(), crate::identite::ENTROPIE_NATIVE)
            .unwrap();
    std::fs::write(dossier.join(crate::identite::FICHIER_NATIF), chiffre).unwrap();
    if historique {
        // Le conteneur natif ne change pas l’identité du canal conservé.
        assert!(hote.identite().is_ok());
        ecrire_identite_historique(&ancien_dossier, &tel);
    }
    assert!(hote.identite().is_err());
    std::fs::remove_dir_all(dossier).unwrap();
}

/// Identité ML-DSA-87 du conteneur natif (preuve hybride du canal), comme l'hôte embarqué.
#[cfg(windows)]
fn identite_mldsa() -> (String, String) {
    let cle = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).unwrap();
    let certificat = rcgen::CertificateParams::new(vec!["accio-pc".into()])
        .unwrap()
        .self_signed(&cle)
        .unwrap();
    (certificat.pem(), cle.serialize_pem())
}

#[cfg(windows)]
fn ecrire_identite_historique(
    dossier: &std::path::Path,
    identite: &rcgen::CertifiedKey<rcgen::KeyPair>,
) {
    std::fs::write(
        dossier.join(crate::config_moteur::CERTIFICAT),
        identite.cert.pem(),
    )
    .unwrap();
    let chiffre = crate::config_moteur::chiffrer_machine(
        identite.signing_key.serialize_pem().as_bytes(),
        crate::identite::ENTROPIE_CLE,
    )
    .unwrap();
    std::fs::write(dossier.join(crate::config_moteur::CLE), chiffre).unwrap();
}

#[test]
fn commandes_limitees_a_la_session_lue_sur_le_moteur() {
    let (cert, port, fil) = serveur(
        vec![
            Echange {
                route: "GET /api/v1/status".into(),
                corps: None,
                statut: 200,
                reponse: json!({"sessions":[{"id":42,"phase":"streaming",
                    "client_name":"Téléphone","mode":"1920x1080@60"}]})
                .to_string(),
            },
            Echange {
                route: "POST /api/v1/session/42/idr".into(),
                corps: None,
                statut: 202,
                reponse: String::new(),
            },
            Echange {
                route: "DELETE /api/v1/session/42".into(),
                corps: None,
                statut: 204,
                reponse: String::new(),
            },
            Echange {
                route: "DELETE /api/v1/session/42".into(),
                corps: None,
                statut: 404,
                reponse: "{}".into(),
            },
            Echange {
                route: "GET /api/v1/status".into(),
                corps: None,
                statut: 200,
                reponse: String::new(),
            },
        ],
        false,
    );
    let client = Natif::ouvrir(cert, port, JETON).expect("client");
    assert!(client.arreter_session(0).is_err());
    assert!(client.demander_image_complete(0).is_err());
    let sessions = client.sessions().expect("sessions");
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.id, 42);
    assert_eq!(session.phase, "streaming");
    assert_eq!(session.client_name.as_deref(), Some("Téléphone"));
    assert_eq!(session.mode, "1920x1080@60");
    client
        .demander_image_complete(session.id)
        .expect("image complète");
    client.arreter_session(session.id).expect("arrêt ciblé");
    assert!(
        client
            .arreter_session(session.id)
            .unwrap_err()
            .contains("404")
    );
    assert!(
        client
            .sessions()
            .err()
            .expect("JSON absent refusé")
            .contains("illisible")
    );
    fil.join().expect("serveur");
}

#[test]
fn fermeture_du_bureau_par_controle_local_epingle() {
    let (cert, port, fil) = serveur(
        vec![Echange {
            route: "DELETE /api/v1/session".into(),
            corps: None,
            statut: 204,
            reponse: String::new(),
        }],
        false,
    );
    Natif::ouvrir(cert, port, JETON)
        .unwrap()
        .fermer_bureau()
        .unwrap();
    fil.join().unwrap();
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

#[test]
fn retrait_natif_refuse_un_identifiant_injecte_avant_le_reseau() {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let moteur = Natif::ouvrir(c.cert.der().clone(), 1, JETON).unwrap();
    for id in [
        "".to_owned(),
        "f".repeat(63),
        "z".repeat(64),
        "../session/1".into(),
        format!("{}\r\nX: test", "a".repeat(64)),
    ] {
        assert_eq!(
            moteur.retirer_identifiant(&id).unwrap_err(),
            "identifiant d’appareil natif invalide"
        );
    }
}

#[cfg(windows)]
#[test]
fn arret_du_coeur_annule_une_reponse_native_en_vol() {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let (arrive, attendre) = std::sync::mpsc::channel();
    let (reprendre, suite) = std::sync::mpsc::channel();
    let (cert, port, serveur) = serveur_identite_avant_reponse(
        vec![Echange {
            route: "GET /api/v1/native/clients".into(),
            corps: None,
            statut: 200,
            reponse: "[]".into(),
        }],
        false,
        &c,
        Some(Box::new(move || {
            arrive.send(()).unwrap();
            suite.recv_timeout(Duration::from_secs(3)).unwrap();
        })),
    );
    let racine =
        std::env::temp_dir().join(format!("accio-coeur-annulation-{}", std::process::id()));
    assert!(!racine.exists());
    let coeur = crate::coeur::Coeur::nouveau(
        crate::coeur::Config {
            racine: racine.clone(),
            journal: racine.join("service.log"),
            moteur: racine,
            identifiants: None,
            base: 48989,
            reseau: false,
            essai: false,
            autonome: true,
            moteur_natif: true,
        },
        Box::new(ServiceEssai),
    );
    let m = Arc::new(Natif::ouvrir(cert, port, JETON).unwrap());
    let autre = coeur.clone();
    let lancement = thread::spawn(move || autre.moteur_natif_lance(m));
    attendre.recv_timeout(Duration::from_secs(3)).unwrap();
    coeur.moteur_arrete(false);
    reprendre.send(()).unwrap();
    assert_eq!(
        lancement.join().unwrap().unwrap_err(),
        "démarrage natif annulé par le superviseur"
    );
    serveur.join().unwrap();
    assert_eq!(coeur.vue_pc()["moteur"], "arrete");
}
