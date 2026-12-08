//! Paquets du socle : manifeste signé, fichiers bornés et refus d'un retour arrière.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

pub const MANIFESTE_MAX: usize = 1024 * 1024;
pub const FICHIER_MAX: u64 = 512 * 1024 * 1024;
const PAQUET_MAX: u64 = 1024 * 1024 * 1024;

/// Clé de publication. Sa partie privée reste hors du dépôt et des journaux.
pub const CLE_PUBLIQUE: [u8; 32] = [
    0xb8, 0xc3, 0x62, 0x7c, 0xfd, 0x50, 0x67, 0xdf, 0x22, 0x43, 0xac, 0x74, 0x7a, 0xa9, 0x61, 0xab,
    0x61, 0xaf, 0x60, 0x95, 0x64, 0xed, 0xef, 0x27, 0x10, 0x27, 0xeb, 0x38, 0x7f, 0x4c, 0x40, 0xc8,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version(pub u32, pub u32, pub u32);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fichier {
    pub chemin: String,
    pub taille: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditeursPilotes {
    pub ecran: Vec<String>,
    pub manette: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifeste {
    pub schema: u32,
    pub sequence: u64,
    pub version: Version,
    pub plateforme: String,
    pub windows_minimum: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editeurs: Option<EditeursPilotes>,
    #[serde(default)]
    pub profil_nvidia: bool,
    #[serde(default)]
    pub coordination_diffusion: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moteur_natif: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_mise_a_jour: Option<String>,
    pub fichiers: Vec<Fichier>,
}

pub fn verifier(
    octets: &[u8],
    signature: &[u8],
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<Manifeste, String> {
    verifier_avec_cle(octets, signature, &CLE_PUBLIQUE, sequence, version, windows)
}

fn verifier_avec_cle(
    octets: &[u8],
    signature: &[u8],
    cle: &[u8],
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<Manifeste, String> {
    if octets.len() > MANIFESTE_MAX || signature.len() != 64 {
        return Err("Taille du manifeste ou de sa signature refusée.".into());
    }
    aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ED25519, cle)
        .verify(octets, signature)
        .map_err(|_| "Signature du manifeste refusée.")?;
    let m: Manifeste =
        serde_json::from_slice(octets).map_err(|e| format!("Manifeste illisible : {e}"))?;
    if m.schema != 1
        || m.plateforme != "x86_64-pc-windows-msvc"
        || windows < m.windows_minimum
        || m.windows_minimum < 22000
    {
        return Err("Paquet incompatible avec ce socle ou cette version de Windows.".into());
    }
    if m.sequence <= sequence || m.version < version {
        return Err("Version ancienne ou déjà traitée : mise à jour refusée.".into());
    }
    if m.fichiers.is_empty() || m.fichiers.len() > 1024 {
        return Err("Nombre de fichiers du paquet refusé.".into());
    }
    let mut noms = std::collections::BTreeSet::new();
    let mut taille = 0u64;
    for f in &m.fichiers {
        chemin_relatif(&f.chemin)?;
        if ["manifeste.json", "manifeste.sig"]
            .iter()
            .any(|nom| f.chemin.eq_ignore_ascii_case(nom))
        {
            return Err(
                "Le manifeste et sa signature ne peuvent pas figurer dans le contenu signé.".into(),
            );
        }
        if !noms.insert(f.chemin.to_ascii_lowercase()) {
            return Err("Deux fichiers du paquet désignent le même chemin.".into());
        }
        if f.taille > FICHIER_MAX
            || f.sha256.len() != 64
            || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Taille ou empreinte de fichier invalide.".into());
        }
        taille = taille
            .checked_add(f.taille)
            .ok_or("Paquet trop volumineux.")?;
        if taille > PAQUET_MAX {
            return Err("Paquet trop volumineux.".into());
        }
    }
    for nom in &noms {
        for (i, _) in nom.match_indices('/') {
            if noms.contains(&nom[..i]) {
                return Err(
                    "Un chemin désigne à la fois un fichier et un dossier du paquet.".into(),
                );
            }
        }
    }
    if !noms.contains("accio-pc.exe") {
        return Err("Exécutable du socle absent du manifeste.".into());
    }
    if m.moteur_natif {
        if m.profil_nvidia || m.coordination_diffusion {
            return Err("Options historiques incompatibles avec le moteur natif.".into());
        }
        for nom in [
            "engine/punktfunk-host.exe",
            "engine/punktfunk-capture-worker.exe",
        ] {
            if !noms.contains(nom) {
                return Err(format!("Composant du moteur natif absent : {nom}."));
            }
        }
        if noms.contains("engine/accio-pc-moteur.exe") {
            return Err("Deux moteurs différents dans le même paquet.".into());
        }
    }
    Ok(m)
}

/// Contrat du paquet complet installé sur le PC, indépendant du protocole de diffusion.
fn verifier_contenu_socle(m: &Manifeste) -> Result<(), String> {
    let moteur: &[&str] = if m.moteur_natif {
        &[
            "engine/punktfunk-host.exe",
            "engine/punktfunk-capture-worker.exe",
        ]
    } else {
        &["engine/accio-pc-moteur.exe"]
    };
    for requis in [
        "accio-pc.exe",
        "accio-pc-reseau.exe",
        "pilotes/ecran/AccioVDD.inf",
        "pilotes/ecran/AccioVDD.cat",
        "pilotes/ecran/AccioVDD.dll",
        "pilotes/manette/ViGEmBus.exe",
    ]
    .into_iter()
    .chain(moteur.iter().copied())
    {
        if !m
            .fichiers
            .iter()
            .any(|f| f.chemin.eq_ignore_ascii_case(requis))
        {
            return Err(format!(
                "Composant manquant dans le manifeste du socle : {requis}."
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub mod telechargement;
#[cfg(windows)]
mod version_windows;

#[derive(Debug)]
pub struct PaquetVerifie {
    manifeste: Manifeste,
    json: Vec<u8>,
    signature: Vec<u8>,
}

impl PaquetVerifie {
    pub fn manifeste(&self) -> &Manifeste {
        &self.manifeste
    }

    pub(crate) fn lire_recu(cache: &Path, cle: &[u8], windows: u32) -> Result<Self, String> {
        let fichier = cache.join("dernier-manifeste");
        ordinaire(&fichier)?;
        let recu = lire_borne(&fichier, MANIFESTE_MAX as u64 + 64)?;
        let (signature, json) = recu
            .split_at_checked(64)
            .ok_or("Reçu de mise à jour incomplet.")?;
        lire_manifeste_signe(
            json.to_vec(),
            signature.to_vec(),
            cle,
            0,
            Version::default(),
            windows,
        )
    }

    #[cfg(windows)]
    pub(crate) fn composants_compte(dossier: &Path) -> Result<Self, String> {
        let windows = crate::materiel::version_windows()?.build;
        let mut paquet =
            lire_manifeste_depuis(dossier, &CLE_PUBLIQUE, 0, Version::default(), windows)?;
        paquet.manifeste.fichiers.retain(|f| {
            f.chemin.starts_with("engine/")
                || f.chemin.starts_with("licences/")
                || f.chemin == crate::reseau::EXECUTABLE
        });
        Ok(paquet)
    }

    pub fn ouvrir(
        dossier: &Path,
        sequence: u64,
        version: Version,
        windows: u32,
    ) -> Result<Self, String> {
        verifier_paquet_avec_cle(dossier, &CLE_PUBLIQUE, sequence, version, windows)
    }
}

/// Vérifie le manifeste et les fichiers avant la première mutation système.
pub fn verifier_paquet(
    dossier: &Path,
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<Manifeste, String> {
    Ok(PaquetVerifie::ouvrir(dossier, sequence, version, windows)?.manifeste)
}

pub(crate) fn verifier_paquet_avec_cle(
    dossier: &Path,
    cle: &[u8],
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<PaquetVerifie, String> {
    let paquet = lire_manifeste_depuis(dossier, cle, sequence, version, windows)?;
    verifier_fichiers(&paquet.manifeste, dossier)?;
    Ok(paquet)
}

fn lire_manifeste_depuis(
    dossier: &Path,
    cle: &[u8],
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<PaquetVerifie, String> {
    ordinaire(dossier)?;
    let manifeste = dossier.join("manifeste.json");
    let signature = dossier.join("manifeste.sig");
    ordinaire(&manifeste).map_err(|e| format!("Manifeste du paquet : {e}"))?;
    ordinaire(&signature).map_err(|e| format!("Signature du manifeste (manifeste.sig) : {e}"))?;
    let json = lire_borne(&manifeste, MANIFESTE_MAX as u64)?;
    let signature = lire_borne(&signature, 64)?;
    lire_manifeste_signe(json, signature, cle, sequence, version, windows)
}

fn lire_manifeste_signe(
    json: Vec<u8>,
    signature: Vec<u8>,
    cle: &[u8],
    sequence: u64,
    version: Version,
    windows: u32,
) -> Result<PaquetVerifie, String> {
    let m = verifier_avec_cle(&json, &signature, cle, sequence, version, windows)?;
    let editeurs = m
        .editeurs
        .as_ref()
        .ok_or("Certificats des pilotes absents du manifeste.")?;
    for liste in [&editeurs.ecran, &editeurs.manette] {
        if liste.is_empty()
            || liste.len() > 16
            || !liste
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Liste de certificats de pilote invalide.".into());
        }
    }
    #[cfg(windows)]
    if let Some(adresse) = &m.source_mise_a_jour {
        telechargement::adresse_base(adresse)?;
    }
    verifier_contenu_socle(&m)?;
    Ok(PaquetVerifie {
        manifeste: m,
        json,
        signature,
    })
}

/// Chemins relatifs portables, sans périphérique DOS, flux alternatif ni remontée.
pub fn chemin_relatif(chemin: &str) -> Result<(), String> {
    if chemin.len() > 240 || chemin.is_empty() {
        return Err("Chemin de paquet invalide.".into());
    }
    for partie in chemin.split('/') {
        let base = partie
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let reserve = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (base.len() == 4
                && (base.starts_with("COM") || base.starts_with("LPT"))
                && base.as_bytes()[3].is_ascii_digit());
        if partie.is_empty()
            || partie.len() > 100
            || partie.ends_with('.')
            || reserve
            || !partie
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("Chemin de paquet invalide.".into());
        }
    }
    Ok(())
}

pub fn lire_borne(chemin: &Path, maximum: u64) -> Result<Vec<u8>, String> {
    let fichier = std::fs::File::open(chemin).map_err(|e| format!("Lecture du fichier : {e}"))?;
    let limite = maximum
        .checked_add(1)
        .ok_or("Limite de lecture invalide.")?;
    let mut octets = Vec::new();
    fichier
        .take(limite)
        .read_to_end(&mut octets)
        .map_err(|e| format!("Lecture du fichier : {e}"))?;
    if octets.len() as u64 > maximum {
        return Err("Fichier trop volumineux.".into());
    }
    Ok(octets)
}

fn ordinaire(chemin: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(chemin)
        .map_err(|e| format!("Fichier du paquet inaccessible : {e}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("Lien de fichier ou de dossier refusé dans le paquet.".into());
        }
    }
    if meta.file_type().is_symlink() {
        return Err("Lien refusé dans le paquet.".into());
    }
    Ok(())
}

/// À appeler sur la copie protégée, juste avant d'en exécuter le moindre fichier.
pub fn verifier_fichiers(m: &Manifeste, dossier: &Path) -> Result<(), String> {
    ordinaire(dossier)?;
    for f in &m.fichiers {
        verifier_fichier(f, dossier)?;
    }
    Ok(())
}

fn verifier_fichier(f: &Fichier, dossier: &Path) -> Result<(), String> {
    chemin_relatif(&f.chemin)?;
    let mut chemin = dossier.to_path_buf();
    for partie in f.chemin.split('/') {
        chemin.push(partie);
        ordinaire(&chemin)?;
    }
    let mut fichier =
        std::fs::File::open(chemin).map_err(|e| format!("Ouverture du fichier signé : {e}"))?;
    if fichier.metadata().map_err(|e| e.to_string())?.len() != f.taille || f.taille > FICHIER_MAX {
        return Err("Taille différente du manifeste signé.".into());
    }
    let mut h = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut lus = 0u64;
    let mut tampon = [0u8; 16384];
    loop {
        let n = fichier
            .read(&mut tampon)
            .map_err(|e| format!("Lecture du fichier signé : {e}"))?;
        if n == 0 {
            break;
        }
        lus += n as u64;
        if lus > f.taille {
            return Err("Taille différente du manifeste signé.".into());
        }
        h.update(&tampon[..n]);
    }
    let empreinte: String = h
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if lus != f.taille || !empreinte.eq_ignore_ascii_case(&f.sha256) {
        return Err("Empreinte différente du manifeste signé.".into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    fn cle() -> Ed25519KeyPair {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new())
            .expect("clé temporaire");
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("clé")
    }
    fn manifeste() -> Manifeste {
        Manifeste {
            schema: 1,
            sequence: 2,
            version: Version(0, 2, 0),
            plateforme: "x86_64-pc-windows-msvc".into(),
            windows_minimum: 22000,
            editeurs: None,
            profil_nvidia: false,
            coordination_diffusion: false,
            moteur_natif: false,
            source_mise_a_jour: None,
            fichiers: vec![Fichier {
                chemin: "accio-pc.exe".into(),
                taille: 3,
                sha256: "00".repeat(32),
            }],
        }
    }
    fn verifier_test(m: &Manifeste, cle: &Ed25519KeyPair) -> Result<Manifeste, String> {
        let octets = serde_json::to_vec(m).expect("JSON");
        verifier_avec_cle(
            &octets,
            cle.sign(&octets).as_ref(),
            cle.public_key().as_ref(),
            1,
            Version(0, 1, 0),
            26100,
        )
    }

    #[test]
    fn paquet_natif_exige_ses_deux_binaires_et_refuse_un_melange() {
        let c = cle();
        let mut m = manifeste();
        let ancien = serde_json::to_value(&m).unwrap();
        assert!(ancien.get("moteur_natif").is_none());
        assert!(
            !serde_json::from_value::<Manifeste>(ancien)
                .unwrap()
                .moteur_natif
        );
        m.moteur_natif = true;
        assert!(verifier_test(&m, &c).is_err());
        for chemin in [
            "engine/punktfunk-host.exe",
            "engine/punktfunk-capture-worker.exe",
        ] {
            m.fichiers.push(Fichier {
                chemin: chemin.into(),
                taille: 1,
                sha256: "00".repeat(32),
            });
        }
        assert!(verifier_test(&m, &c).unwrap().moteur_natif);
        m.profil_nvidia = true;
        assert!(verifier_test(&m, &c).is_err());
        m.profil_nvidia = false;
        m.coordination_diffusion = true;
        assert!(verifier_test(&m, &c).is_err());
        m.coordination_diffusion = false;
        m.fichiers.push(Fichier {
            chemin: "engine/accio-pc-moteur.exe".into(),
            taille: 1,
            sha256: "00".repeat(32),
        });
        assert!(verifier_test(&m, &c).is_err());
    }

    #[test]
    fn manifeste_signe_refuse_les_chemins_dangereux_et_le_retour_arriere() {
        let c = cle();
        assert!(verifier_test(&manifeste(), &c).is_ok());
        for chemin in [
            "../autre.exe",
            "C:/autre.exe",
            "/autre.exe",
            "a\\b.exe",
            "a:flux",
            "CON.exe",
            "a/../b",
            "a.",
            "a ",
            "a//b",
        ] {
            let mut m = manifeste();
            m.fichiers[0].chemin = chemin.into();
            assert!(verifier_test(&m, &c).is_err(), "chemin accepté : {chemin}");
        }
        let mut m = manifeste();
        m.sequence = 1;
        assert!(verifier_test(&m, &c).is_err());
        m.sequence = 3;
        m.version = Version(0, 0, 9);
        assert!(verifier_test(&m, &c).is_err());
    }

    #[test]
    fn compatibilite_doublons_et_tailles_refuses() {
        let c = cle();
        for changer in [
            |m: &mut Manifeste| m.schema = 2,
            |m: &mut Manifeste| m.plateforme = "autre".into(),
            |m: &mut Manifeste| m.windows_minimum = 99999,
            |m: &mut Manifeste| m.fichiers[0].taille = FICHIER_MAX + 1,
            |m: &mut Manifeste| m.fichiers[0].sha256 = "g".repeat(64),
            |m: &mut Manifeste| {
                m.fichiers.push(Fichier {
                    chemin: "ACCIO-PC.EXE/fils".into(),
                    ..m.fichiers[0].clone()
                })
            },
            |m: &mut Manifeste| {
                m.fichiers.push(Fichier {
                    chemin: "MANIFESTE.sig".into(),
                    ..m.fichiers[0].clone()
                })
            },
            |m: &mut Manifeste| {
                let mut f = m.fichiers[0].clone();
                f.chemin = f.chemin.to_uppercase();
                m.fichiers.push(f);
            },
        ] {
            let mut m = manifeste();
            changer(&mut m);
            assert!(verifier_test(&m, &c).is_err());
        }
        assert!(
            verifier(
                &vec![0; MANIFESTE_MAX + 1],
                &[0; 64],
                0,
                Version::default(),
                26100
            )
            .is_err()
        );
    }

    #[test]
    fn empreinte_et_taille_de_chaque_fichier_verifiees() {
        let dossier = std::env::temp_dir().join(format!("accio-paquet-{}", std::process::id()));
        std::fs::create_dir(&dossier).expect("dossier");
        let mut m = manifeste();
        m.fichiers[0].sha256 = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, b"abc")
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::write(dossier.join("accio-pc.exe"), b"abc").expect("fichier");
        assert!(verifier_fichiers(&m, &dossier).is_ok());
        for faux in [b"abd".as_slice(), b"ab", b"abcd"] {
            std::fs::write(dossier.join("accio-pc.exe"), faux).expect("fichier");
            assert!(verifier_fichiers(&m, &dossier).is_err());
        }
        assert!(lire_borne(&dossier.join("accio-pc.exe"), 2).is_err());
        std::fs::remove_file(dossier.join("accio-pc.exe")).expect("retrait du fichier");
        std::fs::remove_dir(&dossier).expect("retrait du dossier");
    }

    #[test]
    fn le_socle_exige_tous_ses_composants_avant_installation() {
        let mut m = manifeste();
        assert!(verifier_contenu_socle(&m).is_err());
        let exemple = m.fichiers[0].clone();
        for chemin in [
            "accio-pc-reseau.exe",
            "engine/accio-pc-moteur.exe",
            "pilotes/ecran/AccioVDD.inf",
            "pilotes/ecran/AccioVDD.cat",
            "pilotes/ecran/AccioVDD.dll",
            "pilotes/manette/ViGEmBus.exe",
        ] {
            m.fichiers.push(Fichier {
                chemin: chemin.into(),
                ..exemple.clone()
            });
        }
        assert!(verifier_contenu_socle(&m).is_ok());
        for i in 0..m.fichiers.len() {
            let mut incomplet = m.clone();
            incomplet.fichiers.remove(i);
            assert!(verifier_contenu_socle(&incomplet).is_err());
        }
        m.moteur_natif = true;
        m.fichiers
            .retain(|f| f.chemin != "engine/accio-pc-moteur.exe");
        assert!(verifier_contenu_socle(&m).is_err());
        for chemin in [
            "engine/punktfunk-host.exe",
            "engine/punktfunk-capture-worker.exe",
        ] {
            m.fichiers.push(Fichier {
                chemin: chemin.into(),
                ..exemple.clone()
            });
        }
        assert!(verifier_contenu_socle(&m).is_ok());
        for i in 0..m.fichiers.len() {
            let mut incomplet = m.clone();
            incomplet.fichiers.remove(i);
            assert!(verifier_contenu_socle(&incomplet).is_err());
        }
    }

    pub(crate) fn paquet_test(racine: &Path, compagnon: &[u8]) -> Manifeste {
        let mut m = manifeste();
        m.editeurs = Some(EditeursPilotes {
            ecran: vec!["ab".repeat(32), "cd".repeat(32)],
            manette: vec!["de".repeat(32)],
        });
        m.fichiers.clear();
        for nom in [
            "accio-pc.exe",
            "accio-pc-reseau.exe",
            "engine/accio-pc-moteur.exe",
            "pilotes/ecran/AccioVDD.inf",
            "pilotes/ecran/AccioVDD.cat",
            "pilotes/ecran/AccioVDD.dll",
            "pilotes/manette/ViGEmBus.exe",
        ] {
            let fichier = racine.join(nom);
            std::fs::create_dir_all(fichier.parent().expect("parent")).expect("dossier");
            let contenu = if nom == "accio-pc.exe" {
                compagnon
            } else {
                b"abc"
            };
            std::fs::write(fichier, contenu).expect("fichier");
            m.fichiers.push(Fichier {
                chemin: nom.into(),
                taille: contenu.len() as u64,
                sha256: aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, contenu)
                    .as_ref()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
            });
        }
        m
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "essai réel avec droits administrateur et dossiers système dédiés"]
    fn installation_reelle_annulee_avant_le_pilote() {
        use crate::installation_windows::{dossiers::Emplacements, socle};
        let lieux = Emplacements::systeme(true).expect("dossiers de l'essai");
        assert!(
            !lieux.programmes.try_exists().expect("programmes")
                && !lieux.donnees.try_exists().expect("données"),
            "dossiers d'essai occupés"
        );
        assert_eq!(
            crate::ecran_virtuel::nombre_peripheriques().expect("pilote"),
            0,
            "pilote déjà installé"
        );
        let test = std::env::current_exe().expect("exécutable du test");
        let cli = test
            .parent()
            .and_then(Path::parent)
            .expect("dossier de compilation")
            .join("accio-pc.exe");
        let exe = lire_borne(&cli, FICHIER_MAX).expect("compiler la CLI dans le même profil");
        let source =
            std::env::temp_dir().join(format!("accio-refus-pilote-{}", std::process::id()));
        std::fs::create_dir(&source).expect("source");
        let m = paquet_test(&source, &exe);
        let c = cle();
        let json = serde_json::to_vec(&m).expect("JSON");
        std::fs::write(source.join("manifeste.sig"), c.sign(&json).as_ref()).expect("signature");
        std::fs::write(source.join("manifeste.json"), json).expect("manifeste");
        let paquet = verifier_paquet_avec_cle(
            &source,
            c.public_key().as_ref(),
            0,
            Version::default(),
            crate::materiel::version_windows().expect("Windows").build,
        )
        .expect("paquet d'essai signé");
        let mut progression = Vec::new();
        let resultat =
            socle::installer_verifie(&source, &paquet, &lieux, None, &mut |p| progression.push(p));
        std::fs::remove_dir_all(&source).expect("retrait du paquet de test");
        let erreur = resultat.expect_err("catalogue synthétique refusé");
        println!("{erreur}");
        for p in &progression {
            println!("{} : {}", p.etape, p.etat);
        }
        assert!(
            erreur.contains("Vérification de confiance Windows"),
            "{erreur}"
        );
        assert!(
            progression
                .iter()
                .any(|p| p.etape == "données" && p.etat == "retiré")
        );
        assert!(!lieux.programmes.try_exists().expect("programmes"));
        assert!(!lieux.donnees.try_exists().expect("données"));
        assert_eq!(
            crate::ecran_virtuel::nombre_peripheriques().expect("pilote"),
            0
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "paquet alpha local et droits administrateur requis"]
    fn annuler_le_socle_alpha_si_windows_refuse_la_racine_du_pilote() -> Result<(), String> {
        use crate::installation_windows::{dossiers::Emplacements, signature, socle};
        let source = std::path::PathBuf::from(
            std::env::var_os("ACCIO_PAQUET_ALPHA").ok_or("Dossier du paquet alpha requis.")?,
        );
        let lieux = Emplacements::systeme(true)?;
        if lieux.programmes.exists()
            || lieux.donnees.exists()
            || crate::ecran_virtuel::nombre_peripheriques()? != 0
        {
            return Err("Installation d’essai ou pilote déjà présent.".into());
        }
        let windows = crate::materiel::version_windows()?.build;
        let paquet = PaquetVerifie::ouvrir(&source, 0, Version::default(), windows)?;
        let editeurs = paquet
            .manifeste()
            .editeurs
            .as_ref()
            .expect("manifeste vérifié");
        let cat = source.join("pilotes/ecran/AccioVDD.cat");
        let refus = signature::verifier_native(&cat, &editeurs.ecran)
            .expect_err("cet essai exige un catalogue de développement refusé");
        assert!(refus.contains("0x800b0109"), "{refus}");
        let mut evenements = Vec::new();
        let erreur = socle::installer_verifie(&source, &paquet, &lieux, None, &mut |p| {
            println!("{} : {}", p.etape, p.etat);
            evenements.push(p);
        })
        .expect_err("l’installation exige un pilote accepté par Windows");
        println!("{erreur}");
        assert!(erreur.contains(&refus), "{erreur}");
        assert!(
            evenements
                .iter()
                .any(|p| p.etape == "données" && p.etat == "retiré")
        );
        assert!(!lieux.programmes.try_exists().expect("programmes"));
        assert!(!lieux.donnees.try_exists().expect("données"));
        assert_eq!(crate::ecran_virtuel::nombre_peripheriques()?, 0);
        Ok(())
    }

    #[test]
    fn paquet_complet_signe_et_certificats_des_deux_pilotes() {
        let c = cle();
        let racine =
            std::env::temp_dir().join(format!("accio-verif-complete-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let contenu = b"abc";
        let mut m = paquet_test(&racine, contenu);
        let signer = |m: &Manifeste| {
            let donnees = serde_json::to_vec(m).expect("JSON");
            std::fs::write(racine.join("manifeste.sig"), c.sign(&donnees).as_ref())
                .expect("signature");
            std::fs::write(racine.join("manifeste.json"), donnees).expect("manifeste");
        };
        let verifier = || {
            verifier_paquet_avec_cle(
                &racine,
                c.public_key().as_ref(),
                0,
                Version::default(),
                26100,
            )
        };
        signer(&m);
        let paquet = verifier().expect("paquet complet");
        #[cfg(windows)]
        {
            let versions = racine.join("versions");
            std::fs::create_dir(&versions).expect("dossier de versions");
            let interrompue = versions.join(format!("preparation-{}", m.sequence));
            std::fs::create_dir(&interrompue).expect("préparation interrompue");
            std::fs::write(interrompue.join("accio-pc.exe"), b"a").expect("copie partielle");
            std::fs::write(interrompue.join("externe.txt"), b"x").expect("fichier étranger");
            assert!(paquet.preparer_version(&racine, &versions).is_err());
            assert!(interrompue.join("externe.txt").exists());
            std::fs::remove_file(interrompue.join("externe.txt")).expect("nettoyage du test");
            let octets = std::fs::read(racine.join("manifeste.json")).expect("manifeste");
            std::fs::write(racine.join("manifeste.json"), b"modifie")
                .expect("altération de la source");
            let version = paquet
                .preparer_version(&racine, &versions)
                .expect("copie de la version");
            assert_eq!(
                std::fs::read(version.join("manifeste.json")).expect("copie"),
                octets
            );
            assert_eq!(
                paquet
                    .preparer_version(&racine, &versions)
                    .expect("relance"),
                version
            );
            std::fs::write(version.join("autre.dll"), contenu).expect("fichier étranger");
            assert!(paquet.preparer_version(&racine, &versions).is_err());
            assert!(version.join("autre.dll").exists());
            std::fs::remove_file(version.join("autre.dll")).expect("retrait du fichier de test");
            std::fs::write(version.join("accio-pc.exe"), b"abd").expect("version altérée");
            assert!(paquet.preparer_version(&racine, &versions).is_err());
            signer(&m);
        }
        assert!(verifier_paquet(&racine, 0, Version::default(), 26100).is_err());
        let moteur = racine.join("engine/accio-pc-moteur.exe");
        std::fs::write(&moteur, b"abd").expect("altération");
        assert!(
            verifier()
                .expect_err("contenu altéré")
                .contains("Empreinte")
        );
        std::fs::write(moteur, contenu).expect("restauration");
        m.editeurs.as_mut().expect("éditeurs").ecran.clear();
        signer(&m);
        assert!(verifier().is_err());
        m.editeurs
            .as_mut()
            .expect("éditeurs")
            .ecran
            .push("ab".repeat(32));
        m.editeurs.as_mut().expect("éditeurs").manette = vec!["invalide".into()];
        signer(&m);
        assert!(verifier().is_err());
        m.editeurs = None;
        signer(&m);
        assert!(verifier().is_err());
        std::fs::remove_dir_all(racine).expect("nettoyage");
    }

    #[test]
    fn signature_verifiee_avant_de_lire_le_json() {
        let c = cle();
        let erreur = verifier_avec_cle(
            b"pas du JSON",
            &[0; 64],
            c.public_key().as_ref(),
            0,
            Version::default(),
            26100,
        )
        .expect_err("refus");
        assert_eq!(erreur, "Signature du manifeste refusée.");
        let octets = serde_json::to_vec(&manifeste()).expect("JSON");
        assert!(
            verifier(
                &octets,
                c.sign(&octets).as_ref(),
                0,
                Version::default(),
                26100
            )
            .is_err()
        );
    }
}
