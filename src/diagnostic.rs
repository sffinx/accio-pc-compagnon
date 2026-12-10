//! Rapport de diagnostic (`diagnostic.creer` du canal) : état du compagnon, matériel, pare-feu,
//! journaux récents. **Rien de personnel** : ni adresse (IP, MAC), ni lien, ni compte, ni nom du
//! PC ou de l'utilisateur, ni code, ni texte collé (les lignes du collage ne portent que le nom de
//! l'appareil dans le moteur et des nombres de caractères). Chaque ligne de journal passe par
//! [`nettoyer`] ; une ligne qui parle d'un code ou d'un mot de passe est retirée entière.
//!
//! Rapports dans `<dossier du service>\Diagnostics`, lisibles par l'utilisateur de la console ;
//! les 5 plus récents sont gardés. Les rapports de l'appli Accio PC (`MBDIAG1` du collage) y vont
//! aussi, en `appli-<date>.json`, complétés par celui du PC ; 5 gardés.
//!
//! Ce dossier est réservé au système et aux administrateurs : sans droits d'administrateur, on ne
//! peut pas le parcourir. Chaque rapport est donc aussi copié dans
//! `%LOCALAPPDATA%\Accio PC\Diagnostics` de l'utilisateur de la console, écrit sous l'identité
//! de cet utilisateur (jamais avec les droits du service : un lien posé dans son profil ne peut
//! rien faire écraser ailleurs) ; 5 gardés par sorte.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Rapports gardés
const GARDES: usize = 5;

/// Un journal à joindre au rapport
pub struct Journal {
    pub titre: &'static str,
    pub chemin: PathBuf,
    /// Dernières lignes gardées
    pub lignes: usize,
    /// Lignes retenues (avant nettoyage)
    pub filtre: fn(&str) -> bool,
}

/// Ce qui va dans le rapport (déjà sans lien ni compte : préparé par le cœur du service)
pub struct Contenu {
    /// Sections « titre : lignes »
    pub sections: Vec<(&'static str, Vec<String>)>,
    pub journaux: Vec<Journal>,
    /// Textes à masquer en plus (nom du PC, de l'utilisateur)
    pub masques: Vec<String>,
}

pub fn toutes_les_lignes(_: &str) -> bool {
    true
}

/// Lignes du moteur qui décrivent une session : poignée de main, mode d'écran, encodeur,
/// rythme d'envoi, santé du lien, avertissements et erreurs
pub fn session_moteur(ligne: &str) -> bool {
    [
        "handshake complete",
        "mirroring",
        "NVENC D3D11 session",
        "encoder open backend",
        "pacing at the link rate",
        "link health",
        " WARN ",
        " ERROR ",
    ]
    .iter()
    .any(|repere| ligne.contains(repere))
}

/// Encodage de la dernière minute de session, d'après les relevés « drive: » du moteur (un toutes
/// les 10 s) : temps moyen par image et part des images encodées après leur échéance. Vaut pour
/// toute carte (NVIDIA, AMD, Intel) : une carte qui ne suit pas le rythme se voit ici.
pub fn resume_encodage(journal: &str) -> Option<String> {
    let champ = |ligne: &str, cle: &str| -> Option<u64> {
        let debut = ligne.find(cle)? + cle.len();
        ligne[debut..]
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    let releves: Vec<(u64, u64, u64)> = journal
        .lines()
        .filter(|l| l.contains("drive: win_ms="))
        .filter_map(|l| {
            Some((
                champ(l, " published=")?,
                champ(l, " over=")?,
                champ(l, "enc_us mean=")?,
            ))
        })
        .filter(|(images, _, _)| *images > 0)
        .collect();
    let derniers = &releves[releves.len().saturating_sub(6)..];
    let images: u64 = derniers.iter().map(|r| r.0).sum();
    if images == 0 {
        return None;
    }
    let en_retard: u64 = derniers.iter().map(|r| r.1.min(r.0)).sum();
    let moyenne_us = derniers.iter().map(|r| r.2 * r.0).sum::<u64>() / images;
    let part = en_retard * 100 / images;
    Some(format!(
        "Encodage, dernière minute de session : {:.1} ms par image, {part} % des images en retard{}",
        moyenne_us as f64 / 1000.0,
        if part >= 25 {
            " (la carte graphique ne suit pas le rythme demandé)"
        } else {
            ""
        }
    ))
}

/// Avertissements et erreurs seulement (journal du moteur)
pub fn avertissements(ligne: &str) -> bool {
    ["Warning:", "Error:", "Fatal:"]
        .iter()
        .any(|niveau| ligne.contains(niveau))
}

/// Crée le rapport et rend son chemin. `lecteur` : SID de l'utilisateur qui pourra le lire.
#[cfg(windows)]
pub fn creer(dossier: &Path, contenu: &Contenu, lecteur: Option<&str>) -> Result<Rapport, String> {
    ecrire(
        dossier,
        "diagnostic",
        "txt",
        rediger(contenu).as_bytes(),
        lecteur,
    )
}

/// Rapport envoyé par l'appli Accio PC (canal à double certificat, `collage`), complété par
/// l'état du PC : `appli-<date>.json`, `{"recu", "appareil", "appli", "pc"}`. `appli` : le JSON
/// de l'appli tel quel (texte s'il n'en est pas) ; `pc` : les lignes du rapport du PC.
#[cfg(windows)]
pub fn creer_appli(
    dossier: &Path,
    appareil: &str,
    appli: &[u8],
    contenu: &Contenu,
    lecteur: Option<&str>,
) -> Result<Rapport, String> {
    let mut appli = serde_json::from_slice::<serde_json::Value>(appli)
        .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(appli).into()));
    // Capture d'écran jointe (JPEG en base64) : un fichier à part, nommé dans le rapport
    if let Some(capture) = appli.get_mut("capture") {
        *capture = match capture
            .as_str()
            .map(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b))
        {
            Some(Ok(jpeg)) if jpeg.starts_with(&[0xFF, 0xD8]) => {
                match ecrire(dossier, "capture", "jpg", &jpeg, lecteur) {
                    Ok(r) => serde_json::Value::String(
                        r.chemin
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    ),
                    Err(e) => serde_json::Value::String(format!("capture non enregistrée : {e}")),
                }
            }
            _ => serde_json::Value::String("capture illisible".into()),
        };
    }
    // Versions en tête : appli (version, build, commit) et compagnon (version, commit)
    let version_appli = appli.get("app").map(|a| {
        let champ = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("?").to_owned();
        format!("{} (build {}, {})", champ("v"), champ("b"), champ("c"))
    });
    let rapport = serde_json::json!({
        "versions": {
            "appli": version_appli,
            "compagnon": format!("{} ({})", env!("CARGO_PKG_VERSION"), env!("ACCIO_COMMIT")),
        },
        "recu": crate::ecran_session::maintenant(),
        "appareil": appareil,
        "appli": appli,
        "pc": rediger(contenu).lines().collect::<Vec<_>>(),
    });
    let texte = serde_json::to_vec_pretty(&rapport).map_err(|e| e.to_string())?;
    ecrire(dossier, "appli", "json", &texte, lecteur)
}

/// Écrit `<prefixe>-<date>.<extension>`, lisible par `lecteur`, et garde les plus récents ;
/// copie aussi chez `lecteur`
#[cfg(windows)]
fn ecrire(
    dossier: &Path,
    prefixe: &str,
    extension: &str,
    octets: &[u8],
    lecteur: Option<&str>,
) -> Result<Rapport, String> {
    crate::dossiers::proteger(dossier, crate::dossiers::SYSTEME)?;
    // SAFETY: fonction sans paramètre d'entrée.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let chemin = dossier.join(format!(
        "{prefixe}-{:04}-{:02}-{:02}-{:02}{:02}{:02}.{extension}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ));
    std::fs::write(&chemin, octets).map_err(|e| format!("{} : {e}", chemin.display()))?;
    let mut droits = String::from("D:P(A;;FA;;;SY)(A;;FA;;;BA)");
    if let Some(sid) = lecteur {
        let _ = write!(droits, "(A;;FR;;;{sid})");
    }
    crate::dossiers::appliquer(&chemin, &droits)?;
    nettoyer_anciens(dossier, prefixe, extension);
    let copie = match lecteur {
        Some(_) => {
            let nom = chemin
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            copier_pour_console(&nom, prefixe, extension, octets).map(Some)
        }
        None => Ok(None),
    };
    Ok(Rapport { chemin, copie })
}

/// Rapport enregistré. `copie` : celle de l'utilisateur de la console (`None` : personne), dont
/// l'échec ne perd pas le rapport et reste à journaliser.
pub struct Rapport {
    pub chemin: PathBuf,
    pub copie: Result<Option<PathBuf>, String>,
}

/// Écrit `nom` dans `%LOCALAPPDATA%\Accio PC\Diagnostics` de l'utilisateur de la console, sous
/// son identité, dans un fil dédié : l'emprunt d'identité meurt avec lui quoi qu'il arrive.
#[cfg(windows)]
fn copier_pour_console(
    nom: &str,
    prefixe: &str,
    extension: &str,
    octets: &[u8],
) -> Result<PathBuf, String> {
    let (nom, prefixe, extension, octets) = (
        nom.to_owned(),
        prefixe.to_owned(),
        extension.to_owned(),
        octets.to_vec(),
    );
    std::thread::Builder::new()
        .name("copie-diagnostic".into())
        .spawn(move || {
            let jeton = JetonConsole::ouvrir()?;
            jeton.emprunter()?;
            let resultat = (|| {
                let dossier = jeton
                    .donnees_locales()?
                    .join("Accio PC")
                    .join("Diagnostics");
                std::fs::create_dir_all(&dossier)
                    .map_err(|e| format!("{} : {e}", dossier.display()))?;
                let chemin = dossier.join(&nom);
                std::fs::write(&chemin, &octets)
                    .map_err(|e| format!("{} : {e}", chemin.display()))?;
                nettoyer_anciens(&dossier, &prefixe, &extension);
                Ok(chemin)
            })();
            // SAFETY: fin de l'emprunt d'identité de ce fil, qui se termine juste après.
            let _ = unsafe { windows::Win32::Security::RevertToSelf() };
            resultat
        })
        .map_err(|e| format!("fil de copie : {e}"))?
        .join()
        .map_err(|_| "fil de copie interrompu".to_owned())?
}

/// Jeton de l'utilisateur ouvert à la console (droit du service, compte système)
#[cfg(windows)]
struct JetonConsole(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl JetonConsole {
    fn ouvrir() -> Result<Self, String> {
        use windows::Win32::System::RemoteDesktop::{
            WTSGetActiveConsoleSessionId, WTSQueryUserToken,
        };
        // SAFETY: fonction sans paramètre.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if session == u32::MAX {
            return Err("aucune session à la console".into());
        }
        let mut jeton = windows::Win32::Foundation::HANDLE::default();
        // SAFETY: sortie dans une variable locale, fermée par Drop.
        unsafe { WTSQueryUserToken(session, &mut jeton) }
            .map_err(|e| format!("utilisateur de la console : {e}"))?;
        Ok(Self(jeton))
    }

    /// Ce fil agit désormais sous l'identité de l'utilisateur
    fn emprunter(&self) -> Result<(), String> {
        // SAFETY: jeton ouvert par `ouvrir`, valide jusqu'à Drop.
        unsafe { windows::Win32::Security::ImpersonateLoggedOnUser(self.0) }
            .map_err(|e| format!("identité de l'utilisateur : {e}"))
    }

    /// `%LOCALAPPDATA%` de l'utilisateur du jeton
    fn donnees_locales(&self) -> Result<PathBuf, String> {
        use std::os::windows::ffi::OsStringExt as _;
        use windows::Win32::UI::Shell::{
            FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
        };
        // SAFETY: identifiant documenté, jeton valide ; chaîne libérée après copie.
        let nom =
            unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, Some(self.0)) }
                .map_err(|e| format!("dossier de l'utilisateur : {e}"))?;
        // SAFETY: chaîne terminée par un zéro rendue par SHGetKnownFolderPath.
        let chemin = PathBuf::from(std::ffi::OsString::from_wide(unsafe { nom.as_wide() }));
        // SAFETY: allocation rendue par SHGetKnownFolderPath, libérée une seule fois.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(nom.0.cast())) };
        Ok(chemin)
    }
}

#[cfg(windows)]
impl Drop for JetonConsole {
    fn drop(&mut self) {
        // SAFETY: jeton ouvert par `ouvrir`, fermé une seule fois.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Garde les rapports les plus récents
fn nettoyer_anciens(dossier: &Path, prefixe: &str, extension: &str) {
    let Ok(entrees) = std::fs::read_dir(dossier) else {
        return;
    };
    let mut rapports: Vec<PathBuf> = entrees
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.strip_prefix(prefixe)
                    .is_some_and(|r| r.starts_with('-') && r.ends_with(&format!(".{extension}")))
            })
        })
        .collect();
    // Le nom porte la date : l'ordre alphabétique est l'ordre chronologique
    rapports.sort();
    let en_trop = rapports.len().saturating_sub(GARDES);
    for ancien in rapports.into_iter().take(en_trop) {
        let _ = std::fs::remove_file(ancien);
    }
}

/// Texte du rapport
pub fn rediger(contenu: &Contenu) -> String {
    let mut r = format!(
        "Accio PC, rapport de diagnostic\nCompagnon {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        env!("ACCIO_COMMIT")
    );
    for (titre, lignes) in &contenu.sections {
        let _ = write!(r, "\n== {titre}\n");
        for l in lignes {
            if let Some(propre) = nettoyer(l, &contenu.masques) {
                let _ = writeln!(r, "{propre}");
            }
        }
    }
    for j in &contenu.journaux {
        let _ = write!(r, "\n== {} (dernières lignes)\n", j.titre);
        match std::fs::read(&j.chemin) {
            Ok(octets) => {
                let texte = String::from_utf8_lossy(&octets);
                let retenues: Vec<&str> = texte.lines().filter(|l| (j.filtre)(l)).collect();
                let debut = retenues.len().saturating_sub(j.lignes);
                for l in &retenues[debut..] {
                    if let Some(propre) = nettoyer(l, &contenu.masques) {
                        let _ = writeln!(r, "{propre}");
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => r.push_str("(absent)\n"),
            Err(e) => {
                let _ = writeln!(r, "(illisible : {})", e.kind());
            }
        }
    }
    r
}

/// Ligne sans donnée personnelle, ou `None` si elle parle d'un code ou d'un mot de passe
pub fn nettoyer(ligne: &str, masques: &[String]) -> Option<String> {
    let minuscules = ligne.to_lowercase();
    let sensible = minuscules.split(|c: char| !c.is_alphanumeric()).any(|mot| {
        matches!(
            mot,
            "pin" | "pins" | "password" | "passwd" | "credentials" | "jeton" | "token"
        )
    }) || [
        "mot de passe",
        "texte collé",
        "code d'appairage",
        "code d'association",
    ]
    .iter()
    .any(|expression| minuscules.contains(expression));
    if sensible {
        return None;
    }
    let mut texte = ligne.to_owned();
    for m in masques.iter().filter(|m| m.chars().count() >= 3) {
        texte = remplacer_sans_casse(&texte, m, "<nom>");
    }
    let mut sortie = String::with_capacity(texte.len());
    let mut mot = String::new();
    for c in texte.chars() {
        if c.is_whitespace() {
            sortie.push_str(&masquer(&mot));
            mot.clear();
            sortie.push(c);
        } else {
            mot.push(c);
        }
    }
    sortie.push_str(&masquer(&mot));
    Some(sortie)
}

fn remplacer_sans_casse(texte: &str, motif: &str, par: &str) -> String {
    let bas = texte.to_lowercase();
    let motif_bas = motif.to_lowercase();
    // Les minuscules ne changent pas la longueur pour les noms usuels ; sinon rien n'est touché
    if bas.len() != texte.len() || motif_bas.is_empty() {
        return texte.to_owned();
    }
    let mut sortie = String::new();
    let mut i = 0;
    while let Some(pos) = bas[i..].find(&motif_bas) {
        sortie.push_str(&texte[i..i + pos]);
        sortie.push_str(par);
        i += pos + motif_bas.len();
    }
    sortie.push_str(&texte[i..]);
    sortie
}

const PONCTUATION: &[char] = &[
    '(', ')', '[', ']', '{', '}', '<', '>', ',', ';', '"', '\'', '«', '»', '`',
];

/// Un mot, masqué s'il est une adresse, un lien, un compte, un nom de réseau, un jeton ou un
/// chemin de profil
fn masquer(mot: &str) -> String {
    let coeur = mot.trim_matches(PONCTUATION);
    if coeur.is_empty() {
        return mot.to_owned();
    }
    let debut = mot.find(coeur).unwrap_or(0);
    let (avant, apres) = (&mot[..debut], &mot[debut + coeur.len()..]);
    let remplace = |par: &str| format!("{avant}{par}{apres}");
    if coeur.contains("://") {
        return remplace("<lien>");
    }
    if let Some((nom, domaine)) = coeur.split_once('@')
        && !nom.is_empty()
        && domaine.contains('.')
    {
        return remplace("<compte>");
    }
    let sans_port = coeur.trim_end_matches(['.', ':']);
    if ipv4(sans_port.split(':').next().unwrap_or(""))
        && !sans_port.starts_with("127.0.0.1")
        && !sans_port.starts_with("0.0.0.0")
    {
        return remplace("<adresse>");
    }
    if ipv6_ou_mac(sans_port) {
        return remplace("<adresse>");
    }
    if coeur
        .to_ascii_lowercase()
        .trim_end_matches('.')
        .ends_with(".ts.net")
    {
        return remplace("<nom>");
    }
    if coeur.len() >= 16
        && coeur
            .chars()
            .all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c))
    {
        return remplace("<jeton>");
    }
    if coeur.len() >= 32 && coeur.chars().all(|c| c.is_ascii_hexdigit()) {
        return remplace("<clé>");
    }
    for separateur in ['\\', '/'] {
        let repere = format!("{separateur}users{separateur}");
        if let Some(pos) = coeur.to_ascii_lowercase().find(&repere) {
            let fin_repere = pos + repere.len();
            let reste = &coeur[fin_repere..];
            let fin_nom = reste.find(separateur).unwrap_or(reste.len());
            let nom = &reste[..fin_nom];
            if !nom.eq_ignore_ascii_case("public") && !nom.is_empty() {
                return remplace(&format!(
                    "{}<compte>{}",
                    &coeur[..fin_repere],
                    &reste[fin_nom..]
                ));
            }
        }
    }
    mot.to_owned()
}

fn ipv4(t: &str) -> bool {
    let parties: Vec<&str> = t.split('.').collect();
    parties.len() == 4
        && parties
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// Adresse IPv6 ou MAC : au moins 4 deux-points (ou « :: »), seulement des chiffres
/// hexadécimaux. Une heure (« 12:34:56.789 ») n'en a que deux.
fn ipv6_ou_mac(t: &str) -> bool {
    let t = t.split('%').next().unwrap_or("");
    let deux_points = t.matches(':').count();
    let tirets = t.matches('-').count();
    let mac_tirets = tirets == 5
        && t.len() == 17
        && t.split('-')
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
    mac_tirets
        || ((deux_points >= 4 || (t.contains("::") && deux_points >= 2))
            && t.chars().any(|c| c.is_ascii_hexdigit())
            && t.chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.'))
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodage_resume_sur_la_derniere_minute() {
        let journal = "x drive: win_ms=10007 published=559 submits=559 parks=1 shed=9 aged=521 au_age_us mean=5905 max=17470 enc_us mean=9000 max=21199 over=310 gap
                       y drive: win_ms=10007 published=301 submits=301 parks=1 shed=0 aged=301 au_age_us mean=7021 max=8382 enc_us mean=10524 max=11756 over=301 gap
";
        let r = super::resume_encodage(journal).unwrap_or_default();
        assert!(r.contains("9.5 ms"), "{r}");
        assert!(r.contains("71 %"), "{r}");
        assert!(r.contains("ne suit pas"), "{r}");
        assert!(super::resume_encodage("rien").is_none());
    }

    use super::*;

    fn n(l: &str) -> Option<String> {
        nettoyer(l, &["POSTE-CAMILLE".into(), "Camille".into()])
    }

    #[test]
    fn adresses_liens_comptes_masques() {
        assert_eq!(
            n("Demande de 192.168.1.30:48989 (iPhone)").as_deref(),
            Some("Demande de <adresse> (iPhone)")
        );
        assert_eq!(
            n("écoute sur 127.0.0.1:48989").as_deref(),
            Some("écoute sur 127.0.0.1:48989")
        );
        assert_eq!(
            n("pair à 100.101.102.103, fd7a:115c:a1e0::1").as_deref(),
            Some("pair à <adresse>, <adresse>")
        );
        assert_eq!(
            n("carte 00:1a:2b:3c:4d:5e ou 00-1A-2B-3C-4D-5E").as_deref(),
            Some("carte <adresse> ou <adresse>")
        );
        assert_eq!(
            n("ouvrir https://login.tailscale.com/a/abc123 maintenant").as_deref(),
            Some("ouvrir <lien> maintenant")
        );
        assert_eq!(
            n("compte nom@exemple.fr actif").as_deref(),
            Some("compte <compte> actif")
        );
        assert_eq!(
            n("nœud bureau.tail1234.ts.net en ligne").as_deref(),
            Some("nœud <nom> en ligne")
        );
        assert_eq!(
            n(r"lancé depuis C:\Users\Camille\AppData\Local\x.exe").as_deref(),
            Some(r"lancé depuis C:\Users\<compte>\AppData\Local\x.exe")
        );
        assert_eq!(
            n(r"C:\Users\quelquun\Desktop\a").as_deref(),
            Some(r"C:\Users\<compte>\Desktop\a")
        );
        assert_eq!(n("PC POSTE-CAMILLE prêt").as_deref(), Some("PC <nom> prêt"));
        assert_eq!(
            n("appareil ABCDEFGHIJKLMNOP refusé").as_deref(),
            Some("appareil <jeton> refusé")
        );
    }

    #[test]
    fn lignes_de_session_du_moteur_retenues() {
        assert!(super::session_moteur(
            "2026-12-10T11:13:53Z  INFO pf_encode_win::nvenc: NVENC D3D11 session: 2442x1230@60"
        ));
        assert!(super::session_moteur(
            "2026-12-10T11:14:50Z  INFO punktfunk_host::telemetry::link_health: link health"
        ));
        assert!(super::session_moteur("2026-12-10T11:14:50Z  WARN x: y"));
        assert!(!super::session_moteur(
            "2026-12-10T11:13:51Z  INFO punktfunk_host::native::stream: speed-test probe"
        ));
    }

    #[test]
    fn heures_et_textes_ordinaires_gardes() {
        let l = "2026-12-03 04:12:33.123 Moteur lancé (processus 1234, session 1)";
        assert_eq!(n(l).as_deref(), Some(l));
        let l = "[2026-12-03 04:12:33.123]: Info: Desktop resolution [2796x1290]";
        assert_eq!(n(l).as_deref(), Some(l));
        let l = "Accès partout : actif, relais actif";
        assert_eq!(n(l).as_deref(), Some(l));
        let l = "Le moteur s'est arrêté (code 1067)";
        assert_eq!(n(l).as_deref(), Some(l));
    }

    #[test]
    fn lignes_sensibles_retirees() {
        assert_eq!(n("Info: PIN: 1234"), None);
        assert_eq!(n("Code d'appairage : 1234"), None);
        assert_eq!(n("texte collé : bonjour"), None);
        assert_eq!(n("mot de passe changé"), None);
        assert_eq!(n("Warning: invalid token"), None);
    }

    #[test]
    fn rapport_complet() {
        let d = std::env::temp_dir().join(format!("accio-diag-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        let journal = d.join("service.log");
        std::fs::write(
            &journal,
            "ligne 1\nconnexion de 10.0.0.2\nlien https://exemple.invalid/a\nPIN 4321\nfin\n",
        )
        .expect("journal");
        let texte = rediger(&Contenu {
            sections: vec![("État", vec!["Moteur : prêt".into()])],
            journaux: vec![
                Journal {
                    titre: "Service",
                    chemin: journal,
                    lignes: 3,
                    filtre: toutes_les_lignes,
                },
                Journal {
                    titre: "Absent",
                    chemin: d.join("absent.log"),
                    lignes: 3,
                    filtre: toutes_les_lignes,
                },
            ],
            masques: vec![],
        });
        assert!(texte.contains("== État\nMoteur : prêt\n"));
        assert!(texte.contains("lien <lien>\nfin\n"));
        assert!(!texte.contains("10.0.0.2") && !texte.contains("4321"));
        assert!(texte.contains("== Absent (dernières lignes)\n(absent)"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
