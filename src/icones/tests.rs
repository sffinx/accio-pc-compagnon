use super::*;

fn reference() -> Bureau {
    Bureau {
        ecrans: vec![
            Ecran {
                id: "gauche".into(),
                cadre: [-1080, -200, 0, 1720],
                travail: [-1080, -200, 0, 1680],
                orientation: 2,
                dpi: [144, 144],
                principal: false,
            },
            Ecran {
                id: "principal".into(),
                cadre: [0, 0, 2560, 1440],
                travail: [0, 0, 2560, 1392],
                orientation: 1,
                dpi: [120, 120],
                principal: true,
            },
        ],
        grille: Grille {
            automatique: false,
            alignee: true,
            mode: 1,
            taille: 48,
            pas: [93, 98],
        },
        positions: BTreeMap::from([
            ("public/Jeu.lnk".into(), [-919, 197]),
            ("privé/Jeu.lnk".into(), [1701, 491]),
            ("corbeille".into(), [21, 1]),
        ]),
    }
}

#[test]
fn retour_exact_apres_permutation_et_nouvelle_lecture() {
    let a = reference();
    let mut b = a.clone();
    b.positions.insert("privé/Jeu.lnk".into(), [-919, 197]);
    b.positions.insert("public/Jeu.lnk".into(), [21, 1]);
    b.positions.insert("corbeille".into(), [1701, 491]);
    let plan = a.mouvements(&b).expect("permutation");
    assert_eq!(plan.len(), 3);
    let mut corrige = b.clone();
    for (id, pos) in plan {
        corrige.positions.insert(id.to_owned(), pos);
    }
    assert!(a == corrige);
    assert!(a.mouvements(&corrige).expect("seconde fin").is_empty());
}

#[test]
fn ecran_absent_ou_remplace_rotation_dpi_et_barre_des_taches() {
    let a = reference();
    for i in 0..11 {
        let mut b = a.clone();
        let e = &mut b.ecrans[0];
        match i {
            0 => e.cadre = [-800, 0, 0, 600],
            1 => e.cadre = [-3840, 0, 0, 2160],
            2 => e.id = "autre moniteur".into(),
            3 => e.orientation = 4,
            4 => e.dpi = [192, 192],
            5 => e.travail[3] -= 20,
            6 => e.principal = true,
            7 => {
                b.ecrans.remove(0);
            }
            8 => b.grille.taille = 32,
            9 => b.grille.alignee = false,
            _ => b.grille.automatique = true,
        }
        assert!(a.mouvements(&b).is_err(), "cas {i}");
    }
}

#[test]
fn nouvel_element_et_suppression_sans_recreation() {
    let a = reference();
    let mut b = a.clone();
    b.positions.remove("privé/Jeu.lnk");
    b.positions.insert("nouveau".into(), [1701, 491]);
    b.positions.insert("corbeille".into(), [12, 12]);
    assert_eq!(
        a.mouvements(&b).expect("corbeille"),
        [("corbeille", [21, 1])]
    );
    b.positions.insert("nouveau".into(), [21, 1]);
    assert!(a.mouvements(&b).is_err());
    b.positions.clear();
    assert!(a.mouvements(&b).is_err());
}

#[test]
fn sauvegarde_chiffree_intacte_sur_reconnexion_et_erreur() {
    let fichier =
        std::env::temp_dir().join(format!("accio-disposition-{}.dpapi", std::process::id()));
    let initial = reference();
    let clair = serde_json::to_vec(std::slice::from_ref(&initial)).expect("encodage");
    let mut donnees = chiffrer_compte(&clair, ENTROPIE).expect("chiffrement");
    ecrire_atomique(&fichier, &donnees).expect("écriture");
    let mut modifie = initial.clone();
    modifie.positions.insert("corbeille".into(), [0, 0]);
    ajouter(&fichier, modifie.clone()).expect("reconnexion");
    assert_eq!(std::fs::read(&fichier).expect("lecture"), donnees);
    assert!(lire(&fichier).expect("déchiffrement") == [initial.clone()]);
    modifie.ecrans.remove(0);
    ajouter(&fichier, modifie.clone()).expect("écran débranché");
    assert!(lire(&fichier).expect("deux dispositions") == [initial, modifie.clone()]);
    donnees[0] ^= 1;
    ecrire_atomique(&fichier, &donnees).expect("erreur simulée");
    assert!(ajouter(&fichier, modifie).is_err());
    assert!(restaurer(&fichier).is_err());
    assert_eq!(std::fs::read(&fichier).expect("lecture"), donnees);
    std::fs::remove_file(&fichier).expect("nettoyage");
    restaurer(&fichier).expect("absence de sauvegarde");
}
