use super::*;

fn surface(nx: i32, ny: i32) -> Bureau {
    let mut b = reference();
    b.ecrans.remove(0);
    let e = &mut b.ecrans[0];
    e.travail = [0, 0, nx * 90, ny * 100];
    e.cadre = e.travail;
    b.grille.pas = [90, 100];
    b.positions.clear();
    b
}

#[test]
fn groupes_sur_les_deux_bords_et_lignes_conservees() {
    let mut b = surface(30, 14);
    for x in [0, 1, 2, 24, 25, 26, 27, 28, 29] {
        for y in 0..14 {
            b.positions
                .insert(format!("{x}-{y}"), [90 * x + 20, 100 * y + 2]);
        }
    }
    let mut c = surface(26, 12);
    c.positions = b.positions.clone();
    assert!(projection::taille(&b, &c).expect("taille") < b.grille.taille);
    c.grille.pas[1] = 85;
    c.grille.taille = 32;
    for (i, p) in c.positions.values_mut().enumerate() {
        *p = [20 + (i as i32 / 14) * 90, 2 + (i as i32 % 14) * 85];
    }
    let plan = projection::plan(&b, &c).expect("placement");
    for (id, p) in plan {
        let [x, y] = b.positions[id];
        assert_eq!(p, [if x < 300 { x } else { x - 4 * 90 }, y / 100 * 85 + 2]);
        c.positions.insert(id.to_owned(), p);
    }
    assert!(projection::conforme(&b, &c).expect("groupes stables"));
}

#[test]
fn transitions_sans_collision_ni_perte() {
    for (w, h) in [(16, 9), (9, 16), (4, 3), (24, 10), (5, 5)] {
        let mut b = surface(w, h);
        for i in 0..w * h {
            if i % 3 != 0 {
                b.positions
                    .insert(format!("objet-{i}"), [i % w * 90 + 21, i / w * 100 + 2]);
            }
        }
        for (x, y) in [(5, 4), (30, 12), (12, 30), (10, 22), (17, 17), (80, 40)] {
            let mut c = surface(x, y);
            c.positions = b.positions.clone();
            c.positions.insert("nouveau".into(), [21, 2]);
            c.positions.remove("objet-1");
            let plan = projection::plan(&b, &c);
            if c.positions.len() > (x * y) as usize {
                assert!(plan.is_err());
                continue;
            }
            let plan = plan.expect("place disponible");
            assert_eq!(plan.len() + 1, c.positions.len());
            let mut occupees = BTreeSet::from([[0, 0]]);
            for (id, [px, py]) in plan {
                assert!(id != "nouveau" && id != "objet-1");
                assert!((0..90 * x).contains(&px) && (0..100 * y).contains(&py));
                assert!(occupees.insert([px / 90, py / 100]));
            }
        }
    }
}

#[test]
fn ecran_secondaire_a_gauche_et_extension_deplacee() {
    let mut b = reference();
    b.positions = BTreeMap::from([("un".into(), [22, 2]), ("deux".into(), [1102, 202])]);
    let mut c = b.clone();
    c.ecrans[0].cadre = [2560, 0, 3640, 1920];
    c.ecrans[0].travail = [2560, 0, 3640, 1880];
    let plan = projection::plan(&b, &c).expect("extension");
    let positions = plan.into_iter().collect::<BTreeMap<_, _>>();
    assert!(positions["un"][0] >= 2560);
    assert!(positions["deux"][0] < 2560);
    c.ecrans.remove(0);
    let plan = projection::plan(&b, &c).expect("écran unique");
    assert_eq!(plan.len(), 2);
    assert_ne!(plan[0].1, plan[1].1);
}

#[test]
fn grille_invalide_ou_nouvelle_icone_protegee() {
    let mut b = surface(10, 8);
    b.positions.insert("origine".into(), [21, 2]);
    let mut c = b.clone();
    c.positions.insert("ajout".into(), [21, 2]);
    assert!(projection::plan(&b, &c).is_err());
    c.grille.pas[0] = 0;
    assert!(projection::plan(&b, &c).is_err());
}

#[test]
fn placement_libre_et_grille_inchangee() {
    let mut b = surface(21, 11);
    b.grille.alignee = false;
    b.positions.insert("a".into(), [169, 123]);
    b.positions.insert("b".into(), [1231, 801]);
    let mut c = b.clone();
    c.positions.insert("a".into(), [1, 2]);
    let plan = projection::plan(&b, &c).expect("sans changement de définition");
    assert_eq!(plan[0].1, [169, 123]);
    c.ecrans[0].travail = [0, 0, 990, 600];
    let plan = projection::plan(&b, &c).expect("placement libre");
    assert_eq!(plan[0].1, [85, 62]);
    assert_eq!(plan[1].1, [616, 401]);
}

fn reference() -> Bureau {
    Bureau {
        taille_temporaire: None,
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
