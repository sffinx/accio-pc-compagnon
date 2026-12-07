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
            let (mut processus, natif) = demarrer_moteur(&exe, &ecran, &cible);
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

struct SansActionMachine;
impl crate::coeur::Service for SansActionMachine {
    fn relever_ecran(&self) -> Result<(), String> {
        panic!("aucune lecture d’écran dans ce test")
    }
    fn relancer_moteur(&self) {
        panic!("aucune relance par le cœur dans ce test")
    }
    fn journal(&self, _: &str) {}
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
) -> (Processus, crate::moteur::natif::Natif) {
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
            let chiffre = std::fs::read(dossier.join(crate::identite::FICHIER_NATIF))
                .map_err(|e| e.to_string())?;
            let identite = crate::identite::dechiffrer_natif(&chiffre)?;
            let jeton =
                std::fs::read_to_string(dossier.join("mgmt-token")).map_err(|e| e.to_string())?;
            let jeton = jeton
                .trim()
                .strip_prefix("PUNKTFUNK_MGMT_TOKEN=")
                .ok_or("format du jeton")?;
            let natif = crate::moteur::natif::Natif::ouvrir(identite.certificat, port, jeton)?;
            natif.appareils()?;
            Ok(natif)
        })();
        if let Ok(natif) = connexion {
            return (processus, natif);
        }
        assert!(
            Instant::now() < limite,
            "délai de disponibilité du moteur dépassé"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
