use super::*;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

fn signe(pc: &str, defi: &str, fin: u64) -> (Autorite, Enveloppe) {
    let cle = Ed25519KeyPair::generate().expect("clé temporaire");
    let ticket = serde_json::json!({"usage":USAGE,"defi":defi,"pc":pc,"poste":1,"etat":"active",
        "emis":1000,"limite":fin,"fin":null})
    .to_string();
    let signature = STANDARD.encode(cle.sign(ticket.as_bytes()).as_ref());
    let a = Autorite {
        url: "",
        publique: cle.public_key().as_ref().try_into().expect("taille"),
    };
    (a, Enveloppe { ticket, signature })
}

#[test]
fn refus_des_faux_des_rejeux_et_des_copies() {
    let (a, mut e) = signe("poste", "defi", 1200);
    assert!(e.verifier(&a, "poste", Some("defi")).is_ok());
    assert!(e.verifier(&a, "poste", Some("autre")).is_err());
    assert!(e.verifier(&a, "autre", None).is_err());
    let (b, _) = signe("poste", "defi", 1200);
    assert!(e.verifier(&b, "poste", None).is_err());
    e.ticket = e.ticket.replace("1200", "1500");
    assert!(e.verifier(&a, "poste", None).is_err());
    let (a, e) = signe("poste", "defi", 1000 + BAIL + 1);
    assert!(e.verifier(&a, "poste", None).is_err());
}

#[test]
fn un_arret_du_serveur_ne_prolonge_jamais_les_droits() {
    let (a, e) = signe("poste", "defi", 1000 + BAIL);
    let mut t = e.verifier(&a, "poste", None).expect("bail valide");
    assert_eq!(
        statut(Some(&t), 1400, 1300, Some(Etat::Connexion)).etat,
        Etat::HorsLigne
    );
    assert_eq!(statut(Some(&t), 1400, 2000, None).etat, Etat::Horloge);
    assert!(!statut(Some(&t), 1000 + BAIL, 1500, Some(Etat::Connexion)).autorise);
    assert!(!statut(None, 1200, 1100, Some(Etat::Signature)).autorise);
    t.fin = Some(1500);
    assert_eq!(
        statut(Some(&t), 1500, 1300, Some(Etat::Connexion)).etat,
        Etat::Expiree
    );
}

#[test]
fn la_limite_du_mode_hors_ligne_ne_remplace_pas_la_fin_de_licence() {
    let (a, e) = signe("poste", "defi", 1000 + BAIL);
    let mut t = e.verifier(&a, "poste", None).expect("bail valide");
    let vue = |t: &Ticket| statut(Some(t), 1200, 1100, Some(Etat::Connexion));
    assert_eq!(vue(&t).limite_hors_ligne, Some(t.limite));
    assert_eq!(vue(&t).fin, None);
    t.fin = Some(t.limite + JOUR);
    assert_eq!(vue(&t).limite_hors_ligne, Some(t.limite));
    assert_eq!(statut(Some(&t), 1200, 1100, None).limite_hors_ligne, None);
    t.fin = Some(t.limite);
    assert_eq!(vue(&t).limite_hors_ligne, None);
    assert_eq!(vue(&t).fin, t.fin);
}

#[test]
fn saisie_compatible_avec_le_copier_coller() {
    let exemple = "A".repeat(26);
    assert_eq!(
        nettoyer(&format!("  {}-{}\r\n", "a".repeat(9), "A".repeat(17))),
        Some(exemple)
    );
    assert_eq!(nettoyer("   "), None);
    assert_eq!(nettoyer("démo"), None);
    assert_eq!(nettoyer(&"0".repeat(26)), None);
}

#[test]
fn protection_du_profil_et_refus_de_la_corruption() {
    let path = std::env::temp_dir().join(hex(&alea::<16>().expect("aléa")));
    let profil = Profil::ouvrir(&path).expect("création");
    let mut b = std::fs::read(&path).expect("profil");
    assert!(!b.windows(32).any(|s| s == profil.secret));
    assert_eq!(profil.pc(), Profil::ouvrir(&path).expect("DPAPI").pc());
    let i = b.len() / 2;
    b[i] ^= 1;
    std::fs::write(&path, b).expect("écriture");
    assert!(matches!(Profil::ouvrir(&path), Err(Etat::Profil)));
    std::fs::remove_file(path).expect("nettoyage");
}

#[test]
#[ignore = "Serveur HTTPS temporaire et autorité locale nécessaires"]
fn activation_https_isolee() {
    let dossier =
        std::path::PathBuf::from(std::env::var_os("ACCIO_TEST_LAB").expect("laboratoire"));
    let param: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dossier.join("test.json")).expect("données"))
            .expect("JSON");
    let ancienne = param["code"].as_str().expect("code de test");
    let nouvelle = param["suite"].as_str().expect("code de transfert");
    let url = param["url"].as_str().expect("URL locale");
    assert!(url.starts_with("https://127.0.0.1:"));
    let a = Autorite {
        url: Box::leak(url.to_owned().into_boxed_str()),
        publique: STANDARD
            .decode(param["publique"].as_str().expect("clé"))
            .expect("base64")
            .try_into()
            .expect("taille"),
    };
    let p = dossier.join("un.dat");
    let q = dossier.join("deux.dat");
    let mut un = Profil::ouvrir(&p).expect("PC 1");
    let mut deux = Profil::ouvrir(&q).expect("PC 2");
    let t = un.consulter(&a, ancienne, &p).expect("activation HTTPS");
    assert_eq!(t.etat, Etat::Active);
    let relu = Profil::ouvrir(&p).expect("profil");
    assert_eq!(
        relu.lire(&a).expect("signature").expect("bail").etat,
        Etat::Active
    );
    assert!(
        !std::fs::read(&p)
            .expect("lecture")
            .windows(ancienne.len())
            .any(|b| b == ancienne.as_bytes())
    );
    assert_eq!(
        deux.consulter(&a, ancienne, &q).expect("limite").etat,
        Etat::Utilisee
    );
    assert_eq!(
        un.consulter(&a, "", &p).expect("transfert").etat,
        Etat::Transferee
    );
    assert_eq!(
        deux.consulter(&a, nouvelle, &q).expect("nouveau PC").etat,
        Etat::Active
    );
    assert_eq!(
        deux.consulter(&a, "", &q).expect("retrait").etat,
        Etat::Revoquee
    );
    let retrait = Profil::ouvrir(&q)
        .expect("profil")
        .lire(&a)
        .expect("signature")
        .expect("retrait");
    assert!(!statut(Some(&retrait), maintenant(), 0, Some(Etat::Connexion)).autorise);
}
