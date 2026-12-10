use super::*;

fn appareil(id: &str, actif: Value) -> Value {
    let c = rcgen::generate_simple_self_signed(vec!["accio-test".into()]).unwrap();
    json!({"name":"Téléphone privé", "uuid": id, "cert": c.cert.pem(), "enabled": actif})
}

fn source(appareils: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({"root":{"uniqueid":"pc-test", "named_devices": appareils}})).unwrap()
}

#[test]
fn garde_identites_noms_et_exclut_desactives() {
    let a = appareil("un", json!("true"));
    let b = appareil("deux", json!(false));
    let mut c = appareil("trois", json!(true));
    c.as_object_mut().unwrap().remove("enabled");
    let src = source(vec![a.clone(), b, c]);
    let m = preparer(&src).unwrap();
    assert_eq!(m.appareils.len(), 2);
    assert_eq!(m.appareils[0].name, "Téléphone privé");
    let cert = CertificateDer::from_pem_slice(a["cert"].as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(m.appareils[0].fingerprint, empreinte(&cert));
    assert_eq!(m.appareils[0].grants, 0x1ff);
    assert_eq!(m.appareils[0].grants_rev, 1);
    assert_eq!(m.recu["source_sha256"], empreinte(&src));
    assert_eq!(m.recu["appareils"][1]["active"], false);
    assert_eq!(m.recu["appareils"][2]["uuid"], "trois");
}

#[test]
fn refuse_ambiguite_et_droits_inconnus_sans_perdre_un_appareil() {
    let a = appareil("un", json!(true));
    for (champ, valeur) in [
        ("enabled", Value::Null),
        ("enabled", json!(1)),
        ("enabled", json!("oui")),
        ("grants", json!(0)),
        ("cert", json!("invalide")),
        (
            "cert",
            json!("-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n"),
        ),
        (
            "cert",
            json!(format!(
                "{}{}",
                a["cert"].as_str().unwrap(),
                a["cert"].as_str().unwrap()
            )),
        ),
        ("name", json!("Téléphone\nprivé")),
        ("name", json!("téléphone\u{202e}")),
        ("name", json!("é".repeat(33))),
        ("uuid", json!("")),
    ] {
        let mut b = a.clone();
        b[champ] = valeur;
        assert!(preparer(&source(vec![b])).is_err(), "champ {champ}");
    }
    let mut b = a.clone();
    b["uuid"] = json!("deux");
    b["enabled"] = json!(false);
    assert!(preparer(&source(vec![a.clone(), b])).is_err());
    assert!(preparer(&source(vec![a, appareil("un", json!(true))])).is_err());
}

#[test]
fn registre_vide_explicite_et_bom_sont_admis_pas_un_format_absent() {
    assert!(preparer(&source(vec![])).unwrap().appareils.is_empty());
    assert!(
        preparer(br#"{"root":{"named_devices":""}}"#)
            .unwrap()
            .appareils
            .is_empty()
    );
    let mut bom = vec![0xef, 0xbb, 0xbf];
    bom.extend(source(vec![]));
    assert!(preparer(&bom).is_ok());
    for s in [
        b"{}".as_slice(),
        b"null",
        br#"{"root":{"named_devices":null}}"#,
        br#"{"root":{"named_devices":[],"devices":[]}}"#,
    ] {
        assert!(preparer(s).is_err());
    }
    assert!(preparer(&vec![b' '; MAX_ETAT + 1]).is_err());
}

#[test]
fn publication_ne_remplace_jamais_une_destination_existante() {
    let d = std::env::temp_dir().join(format!(
        "accio-publication-{}",
        empreinte(&{
            let mut a = [0u8; 16];
            getrandom::fill(&mut a).unwrap();
            a
        })
    ));
    std::fs::create_dir(&d).unwrap();
    let a = d.join("a");
    let b = d.join("b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    std::fs::write(a.join("test"), b"registre").unwrap();
    assert!(deplacer_sans_remplacer(&a, &b).is_err());
    assert_eq!(std::fs::read(a.join("test")).unwrap(), b"registre");
    std::fs::remove_dir(&b).unwrap();
    deplacer_sans_remplacer(&a, &b).unwrap();
    assert!(!a.exists());
    assert_eq!(std::fs::read(b.join("test")).unwrap(), b"registre");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
#[ignore = "droits administrateur requis, uniquement un dossier temporaire synthétique"]
fn migration_protegee_ne_reimporte_pas_apres_revocation() {
    let d = std::env::temp_dir().join(format!(
        "accio-migration-{}",
        empreinte(&{
            let mut a = [0u8; 16];
            getrandom::fill(&mut a).unwrap();
            a
        })
    ));
    crate::dossiers::proteger(&d, crate::dossiers::SYSTEME).unwrap();
    let resultat = std::panic::catch_unwind(|| {
        let src = source(vec![
            appareil("un", json!(true)),
            appareil("deux", json!(false)),
        ]);
        let ancien = d.join("historique.json");
        std::fs::write(&ancien, &src).unwrap();
        let cible = d.join("natif");
        assert_eq!(initialiser(&cible, &src).unwrap(), 1);
        let contenu: Value =
            serde_json::from_slice(&std::fs::read(cible.join(FICHIER)).unwrap()).unwrap();
        assert_eq!(contenu["clients"].as_array().unwrap().len(), 1);
        // Une révocation vide le registre ; une relance ne doit pas ressusciter le client.
        std::fs::write(cible.join(FICHIER), b"{\"clients\":[]}").unwrap();
        assert!(initialiser(&cible, &src).is_err());
        assert_eq!(
            std::fs::read(cible.join(FICHIER)).unwrap(),
            b"{\"clients\":[]}"
        );
        std::fs::remove_file(cible.join(FICHIER)).unwrap();
        assert!(initialiser(&cible, &src).is_err());
        assert!(!cible.join(FICHIER).exists());
        assert_eq!(std::fs::read(ancien).unwrap(), src);
        assert!(!std::fs::read_dir(&d).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".migration-")
        }));
    });
    std::fs::remove_dir_all(d).unwrap();
    if let Err(e) = resultat {
        std::panic::resume_unwind(e);
    }
}

/// Registre produit par le compagnon, relu par le vrai moteur après deux redémarrages.
/// Aucun flux n'est ouvert : pas de capture, d'entrée ou d'installation de périphérique.
#[test]
#[ignore = "moteur natif et écran explicites, droits administrateur, laboratoire isolé"]
fn registre_accepte_par_moteur_reel_et_revocation_persistante() {
    let exe = std::env::var_os("ACCIO_NATIVE_MIGRATION_EXE").expect("moteur explicite");
    let ecran = std::env::var("ACCIO_NATIVE_MIGRATION_MONITOR").expect("écran explicite");
    assert!(Path::new(&exe).is_absolute());
    let d = std::env::temp_dir().join(format!("accio-migration-reelle-{}", std::process::id()));
    assert!(
        !d.exists(),
        "un essai précédent doit être examiné avant reprise"
    );
    crate::dossiers::proteger(&d, crate::dossiers::SYSTEME).unwrap();
    let resultat = std::panic::catch_unwind(|| {
        let actif = appareil("un", json!(true));
        let inactif = appareil("deux", json!(false));
        let cert =
            CertificateDer::from_pem_slice(actif["cert"].as_str().unwrap().as_bytes()).unwrap();
        let refuse =
            CertificateDer::from_pem_slice(inactif["cert"].as_str().unwrap().as_bytes()).unwrap();
        let source = source(vec![actif, inactif]);
        let cible = d.join("natif");
        assert_eq!(initialiser(&cible, &source).unwrap(), 1);
        for etape in 0..3 {
            let (mut processus, natif, _) = demarrer_moteur(&exe, &ecran, &cible);
            let natif = std::sync::Arc::new(natif);
            let coeur = crate::coeur::Coeur::nouveau(
                crate::coeur::Config {
                    racine: d.clone(),
                    journal: d.join("service.log"),
                    moteur: d.clone(),
                    identifiants: None,
                    base: 48989,
                    reseau: false,
                    essai: false,
                    autonome: true,
                    moteur_natif: true,
                },
                Box::new(SansActionMachine),
            );
            coeur.moteur_natif_lance(natif.clone()).unwrap();
            let canal = crate::coeur::Canal(coeur.clone());
            let sortie = crate::canal::tests_sortie();
            use crate::canal::Gestionnaire;
            let etat = canal.traiter(&json!({"id":1,"demande":"etat"}), &sortie);
            assert_eq!(etat["donnees"]["moteur"]["etat"], "pret");
            assert_eq!(
                etat["donnees"]["appareils"].as_array().unwrap().len(),
                if etape < 2 { 1 } else { 0 }
            );
            assert!(!natif.appairage().unwrap().armed);
            assert!(natif.appareil(&refuse).unwrap().is_none());
            if etape < 2 {
                assert_eq!(
                    natif.appareil(&cert).unwrap().as_deref(),
                    Some("Téléphone privé")
                );
                assert_eq!(natif.appareils().unwrap().len(), 1);
            } else {
                assert!(natif.appareil(&cert).unwrap().is_none());
                assert!(natif.appareils().unwrap().is_empty());
            }
            if etape == 1 {
                assert_eq!(etat["donnees"]["appareils"][0]["nom"], "Téléphone privé");
                let id = etat["donnees"]["appareils"][0]["id"].clone();
                let refus = canal.traiter(
                    &json!({"id":2,"demande":"appareils.retirer","parametres":{"id":"../inconnu"}}),
                    &sortie,
                );
                assert_eq!(refus["ok"], false);
                let retire = canal.traiter(
                    &json!({"id":3,"demande":"appareils.retirer","parametres":{"id":id}}),
                    &sortie,
                );
                assert_eq!(retire["ok"], true);
                assert!(natif.appareil(&cert).unwrap().is_none());
                let etat = canal.traiter(&json!({"id":4,"demande":"etat"}), &sortie);
                assert!(etat["donnees"]["appareils"].as_array().unwrap().is_empty());
            }
            coeur.moteur_arrete(false);
            assert_eq!(coeur.vue_pc()["moteur"], "arrete");
            processus.arreter();
            assert!(initialiser(&cible, &source).is_err());
        }
    });
    std::fs::remove_dir_all(d).unwrap();
    if let Err(e) = resultat {
        std::panic::resume_unwind(e);
    }
}

/// Première association réelle (v3), sans capture ni modification des pilotes de la machine :
/// le client QUIC demande l'appairage sous le nom tiré du secret, et l'appareil prouve
/// l'association sur le canal pendant ce temps, comme l'appli.
#[test]
#[ignore = "moteur et client QUIC explicites, droits administrateur, dossier temporaire"]
fn association_native_par_code_manuel_et_annulation() {
    use crate::canal::Gestionnaire;
    use crate::collage::{Evenements, Hote, HoteService, Serveur, client};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::BufReader;
    use std::net::{TcpListener, TcpStream};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let exe = std::env::var_os("ACCIO_NATIVE_MIGRATION_EXE").expect("moteur explicite");
    let client = std::env::var_os("ACCIO_NATIVE_PAIRING_EXE").expect("client QUIC explicite");
    let cle_rsa = std::env::var_os("ACCIO_NATIVE_PAIRING_RSA_KEY")
        .expect("clé RSA éphémère du banc iOS explicite");
    let cle_rsa = std::fs::read_to_string(cle_rsa).expect("lecture de la clé RSA du banc");
    let ecran = std::env::var("ACCIO_NATIVE_MIGRATION_MONITOR").expect("écran explicite");
    assert!(Path::new(&exe).is_absolute() && Path::new(&client).is_absolute());
    let d = std::env::temp_dir().join(format!("accio-association-reelle-{}", std::process::id()));
    assert!(!d.exists());
    crate::dossiers::proteger(&d, crate::dossiers::SYSTEME).unwrap();
    let resultat = std::panic::catch_unwind(|| {
        let cible = d.join("natif");
        initialiser(&cible, &source(vec![])).unwrap();
        let (mut processus, natif, port) = demarrer_moteur(&exe, &ecran, &cible);
        let natif = Arc::new(natif);
        let coeur = crate::coeur::Coeur::nouveau(
            crate::coeur::Config {
                racine: d.clone(),
                journal: d.join("service.log"),
                moteur: d.clone(),
                identifiants: None,
                base: 48989,
                reseau: false,
                essai: true,
                autonome: true,
                moteur_natif: true,
            },
            Box::new(SansActionMachine),
        );
        coeur.moteur_natif_lance(natif.clone()).unwrap();
        let canal = crate::coeur::Canal(coeur.clone());
        let sortie = crate::canal::tests_sortie();
        // Canal du PC, ouvert avant l'association : c'est lui qui reçoit la preuve.
        let hote = Arc::new(
            HoteService::nouveau_natif(
                coeur.clone(),
                crate::presse_papiers::Agent::local(),
                cible.clone(),
                natif.clone(),
                port,
            )
            .unwrap(),
        );
        let certificat_pc = hote.identite().unwrap().certificat.clone();
        let serveur = Serveur::demarrer(
            hote,
            Arc::new(Evenements::default()),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        // Identité ML-DSA-87 de l'appareil, pour le préambule hybride exigé à l'association.
        let cle_pq = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).unwrap();
        let cert_pq = rcgen::CertificateParams::new(vec!["telephone".into()])
            .unwrap()
            .self_signed(&cle_pq)
            .unwrap();
        let signataire = accio_pc_securite::preuve::Signataire::depuis_pem(
            &cert_pq.pem(),
            &cle_pq.serialize_pem(),
        )
        .unwrap();
        for scenario in 0..3 {
            let reponse = canal.traiter(&json!({"id":1,"demande":"association.demarrer"}), &sortie);
            assert_eq!(reponse["ok"], true);
            let code = crate::code_manuel::normaliser(reponse["donnees"]["code"].as_str().unwrap())
                .unwrap();
            let boite = coeur.code_manuel().unwrap();
            let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
            let adresse = ecoute.local_addr().unwrap();
            let serveur_code = std::thread::spawn(move || {
                let (mut flux, _) = ecoute.accept().unwrap();
                flux.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut lecture = BufReader::new(flux.try_clone().unwrap());
                assert_eq!(
                    crate::collage::lire_ligne(&mut lecture, 64)
                        .unwrap()
                        .as_deref(),
                    Some("ACCIOCODE1")
                );
                boite.repondre(&mut lecture, &mut flux).unwrap();
            });
            let mut flux = TcpStream::connect(adresse).unwrap();
            flux.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let contenu = crate::code_manuel::demander(
                &code,
                &mut BufReader::new(flux.try_clone().unwrap()),
                &mut flux,
            )
            .unwrap()
            .unwrap();
            serveur_code.join().unwrap();
            let contenu: Value = serde_json::from_slice(&contenu).unwrap();
            assert_eq!(contenu["moteur"], "natif");
            let certificat_natif = crate::identite::dechiffrer_natif(
                &std::fs::read(cible.join(crate::identite::FICHIER_NATIF)).unwrap(),
            )
            .unwrap()
            .certificat;
            assert_eq!(contenu["empreinte"], empreinte(&certificat_natif));
            // L'appareil tire la clé d'association du secret reçu, comme du QR code.
            let empreinte_pc = accio_pc_securite::preuve::empreinte(&certificat_natif);
            let en_cours = crate::association::EnCours::nouvelle(
                contenu["secret"].as_str().unwrap(),
                &empreinte_pc,
            )
            .unwrap();
            let nom = if scenario == 0 {
                "AAAAAAAAAAAAAAAA".to_owned()
            } else {
                en_cours.nom_demande().to_owned()
            };
            if scenario == 1 {
                assert_eq!(
                    canal.traiter(&json!({"id":2,"demande":"association.annuler"}), &sortie)["ok"],
                    true
                );
            }
            // Même algorithme client que CryptoManager sur iOS, sans clé persistante de téléphone.
            let signing_key = rcgen::KeyPair::from_pem(&cle_rsa).unwrap();
            assert_eq!(signing_key.algorithm(), &rcgen::PKCS_RSA_SHA256);
            let cert = rcgen::CertificateParams::new(vec!["telephone".into()])
                .unwrap()
                .self_signed(&signing_key)
                .unwrap();
            let identite = rcgen::CertifiedKey { cert, signing_key };
            let cert = identite.cert.pem();
            let cle = identite.signing_key.serialize_pem();
            let mut enfant = Processus(
                Command::new(&client)
                    .stdin(Stdio::piped())
                    .creation_flags(0x08000000)
                    .spawn()
                    .unwrap(),
            );
            let mut entree = enfant.0.stdin.take().unwrap();
            writeln!(
                entree,
                "{} {port} {nom} {} {} {}",
                contenu["empreinte"].as_str().unwrap(),
                cert.len(),
                cle.len(),
                u8::from(scenario == 2)
            )
            .unwrap();
            entree.write_all(cert.as_bytes()).unwrap();
            entree.write_all(cle.as_bytes()).unwrap();
            drop(entree);
            let connecter = || {
                client::connecter(
                    serveur.adresse(),
                    certificat_pc.clone(),
                    identite.cert.der().clone(),
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                        identite.signing_key.serialize_der(),
                    )),
                )
            };
            // Pendant la demande QUIC, la preuve d'association sur le canal.
            let prouvee = (scenario == 2).then(|| {
                let fin = Instant::now() + Duration::from_secs(20);
                loop {
                    let issue = connecter()
                        .and_then(|mut f| client::associer(&mut f, &signataire, en_cours.cle()));
                    if issue.is_ok() || Instant::now() >= fin {
                        break issue;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
            if let Some(issue) = prouvee {
                issue.unwrap();
            }
            let fin = Instant::now() + Duration::from_secs(25);
            loop {
                if let Some(statut) = enfant.0.try_wait().unwrap() {
                    if !statut.success() {
                        let etat = canal.traiter(&json!({"id":9,"demande":"etat"}), &sortie);
                        eprintln!("État association : {}", etat["donnees"]["association"]);
                    }
                    assert!(statut.success(), "client QUIC : {statut}");
                    break;
                }
                assert!(Instant::now() < fin, "délai du client QUIC dépassé");
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(natif.sessions().unwrap().is_empty());
            if scenario < 2 {
                assert!(natif.appareils().unwrap().is_empty());
                // Sans association en cours, l'appareil inconnu n'entre pas au canal.
                if let Ok(mut f) = connecter() {
                    assert!(client::associer(&mut f, &signataire, en_cours.cle()).is_err());
                }
            } else {
                assert_eq!(
                    natif.appareil(identite.cert.der()).unwrap().as_deref(),
                    Some("iPhone")
                );
                let etat = canal.traiter(&json!({"id":3,"demande":"etat"}), &sortie);
                assert_eq!(etat["donnees"]["association"]["etat"], "appaire");
                let mut flux = connecter().unwrap();
                client::prouver(&mut flux, &signataire).unwrap();
                client::envoyer(
                    &mut flux,
                    b"ACCIO1\n{\"type\":\"bonjour\",\"protocole\":1}\n",
                )
                .unwrap();
                let bonjour: Value =
                    serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
                assert_eq!(bonjour["type"], "bonjour");
                let pc: Value = serde_json::from_str(&client::ligne(&mut flux).unwrap()).unwrap();
                assert_eq!(pc["diffusion"]["moteur"], "natif");
                assert_eq!(pc["diffusion"]["port"], port);
                assert_eq!(pc["diffusion"]["empreinte"], contenu["empreinte"]);
                drop(flux);
                natif
                    .retirer_identifiant(&empreinte(identite.cert.der()))
                    .unwrap();
                assert!(natif.appareil(identite.cert.der()).unwrap().is_none());
                if let Ok(mut flux) = connecter() {
                    let _ = client::envoyer(&mut flux, b"ACCIO1\n");
                    assert!(client::ligne(&mut flux).is_err());
                }
            }
        }
        serveur.arreter();
        coeur.moteur_arrete(false);
        processus.arreter();
        let (mut relance, natif, _) = demarrer_moteur(&exe, &ecran, &cible);
        assert!(natif.appareils().unwrap().is_empty());
        relance.arreter();
    });
    std::fs::remove_dir_all(d).unwrap();
    if let Err(erreur) = resultat {
        std::panic::resume_unwind(erreur);
    }
}

struct SansActionMachine;
impl crate::coeur::Service for SansActionMachine {
    fn relever_ecran(&self) -> Result<(), String> {
        panic!("aucune lecture d’écran dans ce test")
    }
    fn relancer_moteur(&self) {
        panic!("aucune relance par le cœur dans ce test")
    }
    fn journal(&self, message: &str) {
        eprintln!("{message}");
    }
}

struct Processus(std::process::Child);
impl Processus {
    fn arreter(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}
impl Drop for Processus {
    fn drop(&mut self) {
        self.arreter();
    }
}

fn demarrer_moteur(
    exe: &std::ffi::OsStr,
    ecran: &str,
    dossier: &Path,
) -> (Processus, crate::moteur::natif::Natif, u16) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = tcp.local_addr().unwrap().port();
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port_natif = udp.local_addr().unwrap().port();
    drop((tcp, udp));
    let mut processus = Processus(
        Command::new(exe)
            .args([
                "serve",
                "--mgmt-bind",
                &format!("127.0.0.1:{port}"),
                "--native-port",
                &port_natif.to_string(),
                "--no-mdns",
            ])
            .env("PUNKTFUNK_CONFIG_DIR", dossier)
            .env("PUNKTFUNK_CAPTURE_CONTEXT", "current-user")
            .env("ACCIO_EMBEDDED", "1")
            .env("PUNKTFUNK_CAPTURE_MONITOR", ecran)
            .env("PUNKTFUNK_NO_VIRTUAL_MOUSE", "1")
            .env("PUNKTFUNK_NO_AUDIO_MINT", "1")
            .env("PUNKTFUNK_NO_MIC_INSTALL", "1")
            .env("PUNKTFUNK_PAD_AUDIO", "0")
            .env("PUNKTFUNK_AUDIO_OUTPUT_MODE", "follow_default")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .spawn()
            .unwrap(),
    );
    let limite = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            processus.0.try_wait().unwrap().is_none(),
            "arrêt inattendu du moteur"
        );
        let connexion = (|| -> Result<_, String> {
            let natif = crate::moteur::natif::Natif::charger(dossier, port)?;
            natif.appareils()?;
            Ok(natif)
        })();
        if let Ok(natif) = connexion {
            return (processus, natif, port_natif);
        }
        assert!(
            Instant::now() < limite,
            "délai de disponibilité du moteur dépassé"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
