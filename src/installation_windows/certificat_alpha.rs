//! Approbation explicite du certificat de l'écran pour une alpha privée.
use crate::{installation::Composant, mises_a_jour::Manifeste};
use windows::Win32::Foundation::CRYPT_E_NOT_FOUND;
use windows::Win32::Security::Cryptography::*;
use windows::core::{Error, PCWSTR, w};

pub(super) const CHEMIN: &str = "pilotes/ecran/AccioVDD.cer";
const PROPRIETE: u32 = CERT_FIRST_USER_PROP_ID + 0x341;
const MARQUE: &[u8] = b"Accio PC - certificat du pilote alpha v1";

pub(super) fn verifier_consentement(m: &Manifeste, empreinte: &str) -> Result<(), String> {
    let signe = m.fichiers.iter().any(|f| {
        f.chemin == CHEMIN && f.taille <= 16384 && f.sha256.eq_ignore_ascii_case(empreinte)
    });
    let editeur = m
        .editeurs
        .as_ref()
        .is_some_and(|e| e.ecran.iter().any(|a| a.eq_ignore_ascii_case(empreinte)));
    if !signe
        || !editeur
        || empreinte.len() != 64
        || !empreinte.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Le certificat approuvé ne correspond pas au pilote du manifeste.".into());
    }
    Ok(())
}

struct Magasin(HCERTSTORE);
impl Drop for Magasin {
    fn drop(&mut self) {
        // SÛRETÉ : le magasin est détenu exclusivement par cette valeur.
        unsafe {
            let _ = CertCloseStore(Some(self.0), 0);
        }
    }
}

struct Contexte(*const CERT_CONTEXT);
impl Drop for Contexte {
    fn drop(&mut self) {
        // SÛRETÉ : chaque contexte obtenu de Crypt32 possède une référence.
        unsafe {
            let _ = CertFreeCertificateContext(Some(self.0));
        }
    }
}

pub(super) struct Certificat<'a> {
    pub(super) der: &'a [u8],
    pub(super) racine: bool,
}

impl Certificat<'_> {
    fn ouvrir(&self, lecture: bool) -> Result<Magasin, String> {
        let nom: PCWSTR = if self.racine {
            w!("Root")
        } else {
            w!("TrustedPublisher")
        };
        let mut flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE);
        if lecture {
            flags |= CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG;
        }
        // SÛRETÉ : le nom UTF-16 est statique et terminé par zéro.
        unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                CERT_QUERY_ENCODING_TYPE(0),
                None,
                flags,
                Some(nom.as_ptr().cast()),
            )
        }
        .map(Magasin)
        .map_err(|e| format!("Ouverture du magasin de certificats : {e}"))
    }

    fn modele(&self) -> Result<Contexte, String> {
        // SÛRETÉ : Crypt32 décode le tampon DER borné et copie les données du certificat.
        let p = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, self.der) };
        if p.is_null() {
            return Err(format!(
                "Certificat DER invalide : {}",
                Error::from_thread()
            ));
        }
        Ok(Contexte(p))
    }

    fn trouver(&self, magasin: &Magasin) -> Result<Option<Contexte>, String> {
        let modele = self.modele()?;
        // SÛRETÉ : les deux références restent valides pendant la recherche par émetteur et numéro de série.
        let p = unsafe {
            CertFindCertificateInStore(
                magasin.0,
                X509_ASN_ENCODING,
                0,
                CERT_FIND_EXISTING,
                Some(modele.0.cast()),
                None,
            )
        };
        if p.is_null() {
            let e = Error::from_thread();
            return if e.code() == CRYPT_E_NOT_FOUND {
                Ok(None)
            } else {
                Err(format!("Recherche du certificat : {e}"))
            };
        }
        let c = Contexte(p);
        // SÛRETÉ : les octets sont détenus par le contexte vivant renvoyé par Crypt32.
        let identique = unsafe {
            (*p).cbCertEncoded as usize == self.der.len()
                && !(*p).pbCertEncoded.is_null()
                && std::slice::from_raw_parts((*p).pbCertEncoded, self.der.len()) == self.der
        };
        if !identique {
            return Err("Un autre certificat utilise le même émetteur et numéro de série.".into());
        }
        Ok(Some(c))
    }
}

impl Composant for Certificat<'_> {
    fn nom(&self) -> &'static str {
        if self.racine {
            "certificat-alpha-racine"
        } else {
            "certificat-alpha-éditeur"
        }
    }
    fn present(&self) -> Result<bool, String> {
        Ok(self.trouver(&self.ouvrir(true)?)?.is_some())
    }
    fn installer(&mut self) -> Result<(), String> {
        let magasin = self.ouvrir(false)?;
        let c = self.modele()?;
        let marque = CRYPT_INTEGER_BLOB {
            cbData: MARQUE.len() as u32,
            pbData: MARQUE.as_ptr().cast_mut(),
        };
        // SÛRETÉ : la propriété est copiée en même temps que le contexte. ADD_NEW conserve toute entrée concurrente.
        unsafe {
            CertSetCertificateContextProperty(c.0, PROPRIETE, 0, Some((&raw const marque).cast()))
                .and_then(|()| {
                    CertAddCertificateContextToStore(Some(magasin.0), c.0, CERT_STORE_ADD_NEW, None)
                })
        }
        .map_err(|e| format!("Approbation locale du certificat du pilote : {e}"))
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        let magasin = self.ouvrir(false)?;
        let Some(c) = self.trouver(&magasin)? else {
            return Ok(());
        };
        let mut taille = 0;
        // SÛRETÉ : un premier appel sans tampon mesure la propriété du contexte vivant.
        if let Err(e) =
            unsafe { CertGetCertificateContextProperty(c.0, PROPRIETE, None, &mut taille) }
        {
            return if e.code() == CRYPT_E_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("Lecture de la propriété du certificat : {e}"))
            };
        }
        if taille as usize != MARQUE.len() {
            return Ok(());
        }
        let mut valeur = vec![0u8; taille as usize];
        // SÛRETÉ : Crypt32 reçoit la capacité réelle du tampon et la référence au contexte.
        unsafe {
            CertGetCertificateContextProperty(
                c.0,
                PROPRIETE,
                Some(valeur.as_mut_ptr().cast()),
                &mut taille,
            )
        }
        .map_err(|e| format!("Lecture de la marque du certificat : {e}"))?;
        if valeur != MARQUE {
            return Ok(());
        }
        let p = c.0;
        std::mem::forget(c);
        // SÛRETÉ : la fonction consomme la référence, y compris si elle échoue.
        unsafe { CertDeleteCertificateFromStore(p) }
            .map_err(|e| format!("Retrait du certificat du pilote : {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn le_consentement_designe_le_der_et_lediteur_de_lecran() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let mut m: Manifeste = serde_json::from_value(serde_json::json!({
            "schema":1,"sequence":1,"version":[1,0,0],"plateforme":"x86_64-pc-windows-msvc",
            "windows_minimum":22000,"editeurs":{"ecran":[a],"manette":[b]},
            "fichiers":[{"chemin":CHEMIN,"taille":500,"sha256":a}]
        }))
        .unwrap();
        assert!(verifier_consentement(&m, &a.to_uppercase()).is_ok());
        assert!(verifier_consentement(&m, &b).is_err());
        m.editeurs.as_mut().unwrap().ecran = vec![b];
        assert!(verifier_consentement(&m, &a).is_err());
        m.fichiers.clear();
        assert!(verifier_consentement(&m, &a).is_err());
    }
}
