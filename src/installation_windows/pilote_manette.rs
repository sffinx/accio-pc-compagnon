//! Bus de manette : paquet signé 1.22, produit MSI réellement installé et reçu de propriété.
use crate::installation::Composant;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS};
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, PWSTR};

const EMPREINTE_122: &str = "89220a7865076b342892f98865f3499fb7c4cfd673159e89d352c360fd014c6a";

fn code_produit_valide(code: &str) -> bool {
    code.len() == 38
        && code.bytes().enumerate().all(|(i, b)| match i {
            0 => b == b'{',
            37 => b == b'}',
            9 | 14 | 19 | 24 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn large(t: &str) -> Vec<u16> {
    t.encode_utf16().chain(Some(0)).collect()
}
struct Cle(HKEY);
impl Drop for Cle {
    fn drop(&mut self) {
        // SÛRETÉ : clé ouverte une fois, fermée à la fin de sa portée.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn lire(cle: HKEY, sous_cle: &str, nom: &str) -> Result<Option<String>, String> {
    let sous_cle = large(sous_cle);
    let nom = large(nom);
    let mut tampon = [0u16; 2048];
    let mut taille = size_of_val(&tampon) as u32;
    // SÛRETÉ : clé ouverte, chaînes terminées et tampon dimensionné en octets.
    let r = unsafe {
        RegGetValueW(
            cle,
            PCWSTR(sous_cle.as_ptr()),
            PCWSTR(nom.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(tampon.as_mut_ptr().cast()),
            Some(&mut taille),
        )
    };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    r.ok()
        .map_err(|e| format!("Lecture du produit de manette : {e}"))?;
    if taille == 0 || !taille.is_multiple_of(2) || taille as usize > size_of_val(&tampon) {
        return Err("Valeur de produit invalide.".into());
    }
    let texte = String::from_utf16(&tampon[..taille as usize / 2])
        .map_err(|_| "Valeur de produit non UTF-16.")?;
    Ok(Some(texte.trim_end_matches('\0').into()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Produit {
    pub code: String,
    pub version: String,
}

pub fn produit_installe() -> Result<Option<Produit>, String> {
    let mut produit = None;
    for chemin in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ] {
        let mut brut = HKEY::default();
        let chemin = large(chemin);
        // SÛRETÉ : clé machine en lecture seule, vue 64 bits explicite, fermée par Cle.
        let r = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(chemin.as_ptr()),
                None,
                KEY_READ | KEY_WOW64_64KEY,
                &mut brut,
            )
        };
        if r == ERROR_FILE_NOT_FOUND {
            continue;
        }
        r.ok()
            .map_err(|e| format!("Inventaire des produits : {e}"))?;
        let cle = Cle(brut);
        for i in 0..10_001 {
            if i == 10_000 {
                return Err("Inventaire des produits trop volumineux.".into());
            }
            let mut tampon = [0u16; 256];
            let mut taille = tampon.len() as u32;
            // SÛRETÉ : clé ouverte, tampon de la taille annoncée.
            let r = unsafe {
                RegEnumKeyExW(
                    cle.0,
                    i,
                    Some(PWSTR(tampon.as_mut_ptr())),
                    &mut taille,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            r.ok()
                .map_err(|e| format!("Énumération des produits : {e}"))?;
            let code = String::from_utf16(&tampon[..taille as usize])
                .map_err(|_| "Code produit non UTF-16.")?;
            if lire(cle.0, &code, "DisplayName")?.as_deref() != Some("ViGEm Bus Driver") {
                continue;
            }
            if !code_produit_valide(&code) || produit.is_some() {
                return Err("Inventaire du bus de manette ambigu.".into());
            }
            produit = Some(Produit {
                code,
                version: lire(
                    cle.0,
                    &String::from_utf16_lossy(&tampon[..taille as usize]),
                    "DisplayVersion",
                )?
                .ok_or("Version du bus de manette absente.")?,
            });
        }
    }
    Ok(produit)
}

fn service_present() -> Result<bool, String> {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| crate::service::erreur_systeme("Gestionnaire du bus de manette", e))?;
    match scm.open_service("ViGEmBus", ServiceAccess::QUERY_STATUS) {
        Ok(_) => Ok(true),
        Err(e) if crate::service::absent(&e) => Ok(false),
        Err(e) => Err(crate::service::erreur_systeme(
            "Service du bus de manette",
            e,
        )),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecuManette {
    produit: Option<Produit>,
}

fn verifier_recu(recu: Option<&Produit>, installe: &Produit) -> Result<(), String> {
    let attendu = recu
        .ok_or("Installation du bus interrompue sans identité MSI confirmée : produit conservé.")?;
    if attendu != installe || !code_produit_valide(&installe.code) || installe.version != "1.22.0" {
        return Err("Le produit de manette diffère de celui installé : retrait refusé.".into());
    }
    Ok(())
}

// Un produit préexistant ne donne aucun droit de retrait au compagnon.
fn presence(produit: Option<&Produit>, service: bool) -> Result<bool, String> {
    match (produit, service) {
        (Some(_), true) => Ok(true),
        (Some(_), false) => {
            Err("Le bus de manette est enregistré mais son service est absent.".into())
        }
        (None, true) => {
            Err("Bus de manette présent sans produit MSI : installation conservée.".into())
        }
        (None, false) => Ok(false),
    }
}

pub struct PiloteManette {
    pub installateur: PathBuf,
    pub verificateur: PathBuf,
    pub editeurs: Vec<String>,
    pub recu: PathBuf,
}

impl PiloteManette {
    fn garder(&self, produit: Option<Produit>) -> Result<(), String> {
        let json = serde_json::to_vec(&RecuManette { produit })
            .map_err(|e| format!("Reçu de manette : {e}"))?;
        crate::config_moteur::ecrire_atomique(&self.recu, &json)
    }
}

impl Composant for PiloteManette {
    fn nom(&self) -> &'static str {
        "pilote-manette"
    }
    fn present(&self) -> Result<bool, String> {
        presence(produit_installe()?.as_ref(), service_present()?)
    }
    fn installer(&mut self) -> Result<(), String> {
        if self.present()? {
            return Err("Le bus de manette est apparu pendant l'installation.".into());
        }
        let octets = crate::mises_a_jour::lire_borne(&self.installateur, 64 * 1024 * 1024)?;
        let empreinte: String = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &octets)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if empreinte != EMPREINTE_122 {
            return Err("Paquet du bus de manette 1.22 non reconnu.".into());
        }
        super::signature::verifier(&self.verificateur, &self.installateur, &self.editeurs)?;
        self.garder(None)?;
        let resultat = crate::processus::executer(
            &self.installateur,
            &[
                OsStr::new("/exenoui"),
                OsStr::new("/qn"),
                OsStr::new("/norestart"),
            ],
            Duration::from_secs(300),
        );
        let r = resultat?;
        if r.code != 0 {
            return Err(format!(
                "Installation du bus de manette : code {} ; aucun redémarrage déclenché.",
                r.code
            ));
        }
        let produit = produit_installe()?
            .filter(|p| p.version == "1.22.0")
            .ok_or("Bus de manette attendu absent après installation.")?;
        self.garder(Some(produit))
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        if !self
            .recu
            .try_exists()
            .map_err(|e| format!("Reçu de manette : {e}"))?
        {
            return Ok(());
        }
        let recu: RecuManette =
            serde_json::from_slice(&crate::mises_a_jour::lire_borne(&self.recu, 8192)?)
                .map_err(|e| format!("Reçu de manette invalide : {e}"))?;
        if let Some(p) = produit_installe()? {
            verifier_recu(recu.produit.as_ref(), &p)?;
            let exe = super::dossiers::windows()?.join("System32/msiexec.exe");
            let r = crate::processus::executer(
                &exe,
                &[
                    OsStr::new("/x"),
                    OsStr::new(&p.code),
                    OsStr::new("/qn"),
                    OsStr::new("/norestart"),
                ],
                Duration::from_secs(300),
            )?;
            if r.code == 3010 {
                return Err("Windows demande un redémarrage pour retirer le bus de manette. Redémarrez le PC puis relancez la désinstallation.".into());
            }
            if r.code != 0 {
                return Err(format!("Retrait du bus de manette : code {}.", r.code));
            }
        }
        if produit_installe()?.is_some() {
            return Err("Le produit MSI du bus de manette est encore installé.".into());
        }
        if service_present()? {
            return Err("Windows conserve le service du bus de manette après le retrait MSI. Redémarrez le PC puis relancez la désinstallation.".into());
        }
        std::fs::remove_file(&self.recu).map_err(|e| format!("Retrait du reçu de manette : {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn code_msi_strict_sans_argument_injecte() {
        assert!(code_produit_valide(
            "{12345678-1234-1234-1234-1234567890AB}"
        ));
        for code in [
            "",
            "{a}",
            "../x",
            "{12345678-1234-1234-1234-1234567890AB} /quiet",
        ] {
            assert!(!code_produit_valide(code), "{code}");
        }
    }

    #[test]
    fn retrait_msi_exige_un_recu_termine_et_identique() {
        let p = Produit {
            code: "{12345678-1234-1234-1234-1234567890AB}".into(),
            version: "1.22.0".into(),
        };
        assert!(verifier_recu(None, &p).is_err());
        assert!(verifier_recu(Some(&p), &p).is_ok());
        let modifie = Produit {
            version: "1.23.0".into(),
            ..p.clone()
        };
        assert!(verifier_recu(Some(&p), &modifie).is_err());
    }

    #[test]
    fn les_autres_versions_sont_reconnues_sans_droit_de_retrait() {
        for version in ["1.21.442.0", "1.23.0"] {
            let autre = Produit {
                code: "{12345678-1234-1234-1234-1234567890AB}".into(),
                version: version.into(),
            };
            assert_eq!(presence(Some(&autre), true), Ok(true));
            assert!(presence(Some(&autre), false).is_err());
            assert!(verifier_recu(None, &autre).is_err());
            assert!(verifier_recu(Some(&autre), &autre).is_err());
        }
        assert!(presence(None, true).is_err());
        assert_eq!(presence(None, false), Ok(false));
    }

    #[test]
    fn detection_reelle_sans_installer_ni_retirer() {
        let produit = produit_installe().expect("inventaire");
        if let Some(p) = produit {
            assert!(code_produit_valide(&p.code));
            let composant = PiloteManette {
                installateur: PathBuf::from("paquet-absent.exe"),
                verificateur: PathBuf::from("accio-pc.exe"),
                editeurs: vec![],
                recu: PathBuf::from("recu-absent.json"),
            };
            if service_present().expect("inventaire du service") {
                assert!(composant.present().expect("détection"));
            } else {
                assert!(composant.present().is_err());
            }
        }
    }
}
