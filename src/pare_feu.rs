//! Pare-feu de Windows : règles du groupe « Accio PC », par l'API du pare-feu (`INetFwPolicy2`).
//!
//! - streaming (le moteur) : TCP base − 5, base, base + 21 ; UDP base + 9, + 10, + 11, + 13.
//!   **Jamais base + 1** : c'est l'administration du moteur, réservée à ce PC ;
//! - collage (le compagnon) : TCP base − 3 ;
//!   ces deux-là depuis le réseau local seulement (`LocalSubnet`, cartes filaires et sans fil) :
//!   à distance, les appareils passent par le pont réseau, qui relaie par la boucle locale ;
//! - accès partout (le pont réseau) : UDP entrant, tous ports, toutes adresses. Ce sont les
//!   connexions directes entre appareils ; sans elles, le trafic passe par les relais de
//!   Tailscale, plus lents.
//!
//! Tous profils de réseau : Windows classe d'abord un nouveau réseau en « public ».
//!
//! `installer` est idempotente : elle retire d'abord les règles du groupe, puis toute autre règle
//! qui vise nos programmes. Ce sont d'ordinaire celles d'une invite du pare-feu (« Query User »
//! dans leur identifiant ; par l'API, leur nom est celui du programme). Acceptée, une invite
//! ouvre le programme sur tous les ports depuis toutes les adresses ; annulée, elle le bloque sur
//! les réseaux privés et publics, et un blocage l'emporte sur toute autorisation (constaté le
//! 2026-12-03 avec le moteur d'essai : deux règles de blocage).
//!
//! Plusieurs règles peuvent porter le même nom : chaque règle à retirer est d'abord renommée d'un
//! nom unique, puis retirée par ce nom. Aucune autre règle n'est touchée.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NET_FW_ACTION_ALLOW, NET_FW_IP_PROTOCOL_TCP,
    NET_FW_IP_PROTOCOL_UDP, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN, NetFwPolicy2, NetFwRule,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::{VARIANT, VT_DISPATCH, VariantClear};
use windows::core::{BSTR, Interface};

/// Groupe des règles d'Accio PC dans le pare-feu
pub const GROUPE: &str = "Accio PC";

/// Écart du collage depuis la base (servi par le compagnon, pas par le moteur)
const ECART_COLLAGE: i32 = crate::collage::ECART;

/// Programmes et port de base du moteur
pub struct Programmes {
    pub moteur: PathBuf,
    pub compagnon: PathBuf,
    pub pont: PathBuf,
    pub base: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Protocole {
    Tcp,
    Udp,
}

/// Une règle entrante d'autorisation
#[derive(Debug, PartialEq, Eq)]
pub struct Regle {
    pub nom: String,
    pub programme: PathBuf,
    pub protocole: Protocole,
    /// Ports locaux (« 48984,48989 ») ; `None` : tous
    pub ports: Option<String>,
    /// Réseau local seulement (sinon toutes adresses)
    pub local: bool,
}

fn regle_collage(compagnon: &Path, base: u16) -> Result<Regle, String> {
    let port = crate::ports::port(base, ECART_COLLAGE).ok_or("port de collage invalide")?;
    Ok(Regle {
        nom: format!("{GROUPE} - collage ({port}/TCP)"),
        programme: compagnon.to_path_buf(),
        protocole: Protocole::Tcp,
        ports: Some(port.to_string()),
        local: true,
    })
}

/// Les règles d'Accio PC pour ces programmes
pub fn regles(p: &Programmes) -> Result<Vec<Regle>, String> {
    let port = |ecart: i32| {
        u16::try_from(i32::from(p.base) + ecart)
            .map_err(|_| format!("port de base {} invalide", p.base))
    };
    let liste = |ecarts: &[i32]| -> Result<String, String> {
        Ok(ecarts
            .iter()
            .map(|&e| port(e).map(|v| v.to_string()))
            .collect::<Result<Vec<_>, _>>()?
            .join(","))
    };
    Ok(vec![
        Regle {
            nom: format!("{GROUPE} - streaming (TCP)"),
            programme: p.moteur.clone(),
            protocole: Protocole::Tcp,
            // Ceux du moteur, sauf le collage et l'administration
            ports: Some(liste(
                &crate::ports::ECARTS_TCP
                    .into_iter()
                    .filter(|&e| e != ECART_COLLAGE && e != crate::ports::ECART_ADMINISTRATION)
                    .collect::<Vec<_>>(),
            )?),
            local: true,
        },
        Regle {
            nom: format!("{GROUPE} - streaming (UDP)"),
            programme: p.moteur.clone(),
            protocole: Protocole::Udp,
            ports: Some(liste(&crate::ports::ECARTS_UDP)?),
            local: true,
        },
        regle_collage(&p.compagnon, p.base)?,
        Regle {
            nom: format!("{GROUPE} - accès partout (UDP)"),
            programme: p.pont.clone(),
            protocole: Protocole::Udp,
            ports: None,
            local: false,
        },
    ])
}

/// Règles persistantes d'une installation précise. Le collage gère sa règle pendant l'écoute.
pub fn regles_installation(p: &Programmes, essai: bool) -> Result<Vec<Regle>, String> {
    nommer_installation(regles(p)?, p, essai)
}

/// Punktfunk expose QUIC et sa découverte mDNS sur le réseau local uniquement.
pub fn regles_natives(p: &Programmes) -> Result<Vec<Regle>, String> {
    let media = crate::ports::port(p.base, 9).ok_or("port média natif invalide")?;
    let mut liste = regles(p)?;
    liste.retain(|r| r.programme != p.moteur || r.protocole != Protocole::Tcp);
    for r in &mut liste {
        if r.programme == p.moteur {
            r.ports = Some(format!("{media},5353"));
        }
    }
    Ok(liste)
}

pub(crate) fn regles_du_service(p: &Programmes, socle: bool) -> Result<Vec<Regle>, String> {
    if !socle {
        return regles_natives(p);
    }
    let mut regles = regles_installation_natives(p, false)?;
    regles.push(regle_collage(&p.compagnon, p.base)?);
    Ok(regles)
}

pub fn regles_installation_natives(p: &Programmes, essai: bool) -> Result<Vec<Regle>, String> {
    nommer_installation(regles_natives(p)?, p, essai)
}

fn nommer_installation(
    mut liste: Vec<Regle>,
    p: &Programmes,
    essai: bool,
) -> Result<Vec<Regle>, String> {
    let prefixe = if essai {
        "Accio PC - installation essai"
    } else {
        "Accio PC - socle"
    };
    liste.retain(|r| r.programme != p.compagnon);
    for (i, regle) in liste.iter_mut().enumerate() {
        regle.nom = format!("{prefixe} - {}", i + 1);
    }
    Ok(liste)
}

fn correspond_precisement(regle: &INetFwRule, cible: &Regle) -> Result<bool, String> {
    // SÛRETÉ : interfaces COM valides, uniquement lectures des propriétés de la règle.
    (|| unsafe {
        Ok(String::from_utf16_lossy(&regle.Name()?) == cible.nom
            && String::from_utf16_lossy(&regle.Grouping()?) == GROUPE
            && meme_chemin(
                &String::from_utf16_lossy(&regle.ApplicationName()?),
                &cible.programme,
            )
            && regle.Protocol()?
                == match cible.protocole {
                    Protocole::Tcp => 6,
                    Protocole::Udp => 17,
                }
            && String::from_utf16_lossy(&regle.LocalPorts()?)
                == cible.ports.as_deref().unwrap_or("*")
            && String::from_utf16_lossy(&regle.RemotePorts()?) == "*"
            && String::from_utf16_lossy(&regle.RemoteAddresses()?)
                == if cible.local { "LocalSubnet" } else { "*" }
            && String::from_utf16_lossy(&regle.LocalAddresses()?) == "*"
            && String::from_utf16_lossy(&regle.InterfaceTypes()?)
                == if cible.local { "Lan,Wireless" } else { "All" }
            && regle.Direction()? == NET_FW_RULE_DIR_IN
            && regle.Action()? == NET_FW_ACTION_ALLOW
            && regle.Profiles()? == NET_FW_PROFILE2_ALL.0
            && regle.Enabled()?.as_bool())
    })()
    .map_err(|e: windows::core::Error| format!("Lecture précise du pare-feu : {e}"))
}

fn trouver_precises(r: &INetFwRules, cibles: &[Regle]) -> Result<Vec<INetFwRule>, String> {
    let mut trouvees = Vec::new();
    let mut noms = std::collections::BTreeSet::new();
    for regle in toutes(r)? {
        // SÛRETÉ : interface COM valide.
        let nom = String::from_utf16_lossy(
            &unsafe { regle.Name() }.map_err(|e| format!("Nom de règle : {e}"))?,
        );
        if let Some(cible) = cibles.iter().find(|c| c.nom == nom) {
            if !noms.insert(nom) || !correspond_precisement(&regle, cible)? {
                return Err("Une règle de l'installation a été remplacée ou modifiée : retrait automatique refusé.".into());
            }
            trouvees.push(regle);
        }
    }
    Ok(trouvees)
}

pub fn presentes_precises(cibles: &[Regle]) -> Result<bool, String> {
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé et politique valide.
    let r = unsafe { politique()?.Rules() }.map_err(|e| format!("Règles : {e}"))?;
    let nombre = trouver_precises(&r, cibles)?.len();
    if nombre == 0 {
        Ok(false)
    } else if nombre == cibles.len() {
        Ok(true)
    } else {
        Err("Règles de l'installation incomplètes : reprendre son retrait.".into())
    }
}

/// Réoriente uniquement les chemins. Une interruption peut laisser un mélange des deux versions.
pub(crate) fn basculer_programmes(anciennes: &[Regle], cibles: &[Regle]) -> Result<(), String> {
    if anciennes.len() != cibles.len()
        || cibles.is_empty()
        || anciennes.iter().zip(cibles).any(|(a, b)| {
            a.nom != b.nom || a.protocole != b.protocole || a.ports != b.ports || a.local != b.local
        })
    {
        return Err("Politiques de pare-feu incompatibles pour la bascule.".into());
    }
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé sur ce fil.
    let regles =
        unsafe { politique()?.Rules() }.map_err(|e| format!("Règles de la bascule : {e}"))?;
    let mut vus = std::collections::BTreeSet::new();
    let mut changements = Vec::new();
    for regle in toutes(&regles)? {
        // SÛRETÉ : interface valide pendant cette énumération.
        let nom = String::from_utf16_lossy(
            &unsafe { regle.Name() }.map_err(|e| format!("Nom de règle : {e}"))?,
        );
        if let Some(i) = cibles.iter().position(|c| c.nom == nom) {
            if !vus.insert(i) {
                return Err("Nom de règle en double pendant la bascule.".into());
            }
            if !correspond_precisement(&regle, &cibles[i])? {
                if !correspond_precisement(&regle, &anciennes[i])? {
                    return Err("Règle de pare-feu modifiée en dehors du socle.".into());
                }
                changements.push((regle, &cibles[i]));
            }
        }
    }
    if vus.len() != cibles.len() {
        return Err("Règle de pare-feu de la bascule absente.".into());
    }
    for (regle, cible) in changements {
        // SÛRETÉ : interface de la règle contrôlée et chaîne possédée pendant l'appel.
        unsafe {
            regle.SetApplicationName(&BSTR::from(cible.programme.to_string_lossy().as_ref()))
        }
        .map_err(|e| format!("Changement du programme autorisé : {e}"))?;
    }
    if !presentes_precises(cibles)? {
        return Err("Vérification des règles après bascule impossible.".into());
    }
    Ok(())
}

pub fn installer_precises(cibles: &[Regle]) -> Result<(), String> {
    if presentes_precises(cibles)? {
        return Ok(());
    }
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé et politique valide.
    let r = unsafe { politique()?.Rules() }.map_err(|e| format!("Règles : {e}"))?;
    for cible in cibles {
        poser(&r, cible)?;
    }
    Ok(())
}

pub fn retirer_precises(cibles: &[Regle]) -> Result<(), String> {
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé et politique valide.
    let r = unsafe { politique()?.Rules() }.map_err(|e| format!("Règles : {e}"))?;
    for regle in trouver_precises(&r, cibles)? {
        retirer_regle(&r, &regle)?;
    }
    Ok(())
}

/// COM initialisé pour le fil courant le temps d'une opération
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn initialiser() -> Result<Com, String> {
        // SAFETY: initialisation de COM pour ce fil, défaite par Drop si elle a eu lieu.
        let r = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if r.is_ok() {
            Ok(Com(true))
        } else if r == RPC_E_CHANGED_MODE {
            // Déjà initialisé autrement sur ce fil : utilisable tel quel
            Ok(Com(false))
        } else {
            Err(format!("COM : {}", windows::core::Error::from_hresult(r)))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: équilibre le CoInitializeEx réussi de ce fil.
            unsafe { CoUninitialize() };
        }
    }
}

fn politique() -> Result<INetFwPolicy2, String> {
    // SAFETY: COM initialisé par l'appelant (`Com`).
    unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("pare-feu : {e}"))
}

/// Toutes les règles du pare-feu
fn toutes(regles: &INetFwRules) -> Result<Vec<INetFwRule>, String> {
    // SAFETY: objet COM valide.
    let inconnu = unsafe { regles._NewEnum() }.map_err(|e| format!("règles : {e}"))?;
    let enumeration: IEnumVARIANT = inconnu.cast().map_err(|e| format!("règles : {e}"))?;
    let mut sortie = Vec::new();
    loop {
        let mut v = [VARIANT::default()];
        let mut n = 0u32;
        // SAFETY: tableau d'un élément ; chaque élément rendu est libéré par VariantClear.
        let r = unsafe { enumeration.Next(&mut v, &mut n) };
        if r.is_err() || n == 0 {
            break;
        }
        // SAFETY: lecture du type puis, s'il le dit, de l'interface ; copie (AddRef) avant de
        // libérer la variante.
        unsafe {
            if v[0].Anonymous.Anonymous.vt == VT_DISPATCH
                && let Some(d) = (*v[0].Anonymous.Anonymous.Anonymous.pdispVal).clone()
                && let Ok(regle) = d.cast::<INetFwRule>()
            {
                sortie.push(regle);
            }
            let _ = VariantClear(&mut v[0]);
        }
    }
    Ok(sortie)
}

fn texte(b: windows::core::Result<BSTR>) -> String {
    b.map(|b| String::from_utf16_lossy(&b)).unwrap_or_default()
}

fn meme_chemin(a: &str, b: &Path) -> bool {
    !a.is_empty() && a.eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Règle d'Accio PC (`Some(true)`), autre règle qui vise un de nos programmes
/// (`Some(false)`), ou règle sans rapport (`None`)
fn concernee(regle: &INetFwRule, programmes: &[&Path]) -> Option<bool> {
    // SAFETY: objet COM valide ; lectures seules.
    let (groupe, programme) = unsafe { (texte(regle.Grouping()), texte(regle.ApplicationName())) };
    if groupe == GROUPE {
        Some(true)
    } else if programmes.iter().any(|p| meme_chemin(&programme, p)) {
        Some(false)
    } else {
        None
    }
}

/// Retire les règles du groupe, et toute autre règle qui vise ces programmes. Rend le nombre
/// retiré.
fn retirer_avec(r: &INetFwRules, programmes: &[&Path]) -> Result<usize, String> {
    let a_retirer: Vec<INetFwRule> = toutes(r)?
        .into_iter()
        .filter(|regle| concernee(regle, programmes).is_some())
        .collect();
    let mut retirees = 0;
    for regle in &a_retirer {
        retirer_regle(r, regle)?;
        retirees += 1;
    }
    Ok(retirees)
}

/// Pose les règles d'Accio PC (droits d'administrateur). Idempotente. Rend le nombre de
/// règles posées et le nombre de règles retirées avant.
pub fn installer(p: &Programmes) -> Result<(usize, usize), String> {
    installer_regles(p, regles(p)?)
}

pub fn installer_natif(p: &Programmes) -> Result<(usize, usize), String> {
    installer_regles(p, regles_natives(p)?)
}

fn installer_regles(p: &Programmes, liste: Vec<Regle>) -> Result<(usize, usize), String> {
    let _com = Com::initialiser()?;
    let politique = politique()?;
    // SAFETY: objet COM valide.
    let r = unsafe { politique.Rules() }.map_err(|e| format!("règles : {e}"))?;
    let retirees = retirer_avec(&r, &[&p.moteur, &p.compagnon, &p.pont])?;
    for regle in &liste {
        poser(&r, regle)?;
    }
    Ok((liste.len(), retirees))
}

fn retirer_regle(r: &INetFwRules, regle: &INetFwRule) -> Result<(), String> {
    let mut alea = [0u8; 8];
    getrandom::fill(&mut alea).map_err(|e| format!("aléa : {e}"))?;
    let unique = format!("Accio PC - retrait {:016x}", u64::from_le_bytes(alea));
    // SÛRETÉ : interfaces COM valides ; nom unique pour ne retirer que cette règle.
    unsafe {
        regle
            .SetName(&BSTR::from(unique.as_str()))
            .and_then(|()| r.Remove(&BSTR::from(unique.as_str())))
    }
    .map_err(|e| format!("retrait d'une règle : {e}"))
}

fn poser(r: &INetFwRules, regle: &Regle) -> Result<(), String> {
    // SAFETY: COM initialisé ; objet créé pour cette règle.
    let nouvelle: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("règle : {e}"))?;
    // SAFETY: objet COM valide ; chaînes copiées par l'API.
    (|| unsafe {
        nouvelle.SetName(&BSTR::from(regle.nom.as_str()))?;
        nouvelle.SetGrouping(&BSTR::from(GROUPE))?;
        nouvelle.SetApplicationName(&BSTR::from(regle.programme.to_string_lossy().as_ref()))?;
        nouvelle.SetProtocol(match regle.protocole {
            Protocole::Tcp => NET_FW_IP_PROTOCOL_TCP.0,
            Protocole::Udp => NET_FW_IP_PROTOCOL_UDP.0,
        })?;
        if let Some(ports) = &regle.ports {
            nouvelle.SetLocalPorts(&BSTR::from(ports.as_str()))?;
        }
        if regle.local {
            nouvelle.SetRemoteAddresses(&BSTR::from("LocalSubnet"))?;
            nouvelle.SetInterfaceTypes(&BSTR::from("Lan,Wireless"))?;
        }
        nouvelle.SetDirection(NET_FW_RULE_DIR_IN)?;
        nouvelle.SetAction(NET_FW_ACTION_ALLOW)?;
        nouvelle.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        nouvelle.SetEnabled(VARIANT_TRUE)?;
        r.Add(&nouvelle)
    })()
    .map_err(|e: windows::core::Error| format!("règle « {} » : {e}", regle.nom))
}

/// Cycle du serveur de collage : seule la règle de cet exécutable et de ce port est touchée.
pub fn installer_collage(compagnon: &Path, base: u16) -> Result<(), String> {
    let regle = regle_collage(compagnon, base)?;
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé et politique valide pendant l'appel.
    let r = unsafe { politique()?.Rules() }.map_err(|e| format!("règles : {e}"))?;
    retirer_collage_avec(&r, &regle)?;
    poser(&r, &regle)
}

pub fn retirer_collage(compagnon: &Path, base: u16) -> Result<(), String> {
    let regle = regle_collage(compagnon, base)?;
    let _com = Com::initialiser()?;
    // SÛRETÉ : COM initialisé et politique valide pendant l'appel.
    let r = unsafe { politique()?.Rules() }.map_err(|e| format!("règles : {e}"))?;
    retirer_collage_avec(&r, &regle)
}

fn retirer_collage_avec(r: &INetFwRules, cible: &Regle) -> Result<(), String> {
    for regle in toutes(r)? {
        // SÛRETÉ : interface COM valide, lecture des propriétés uniquement.
        let correspond = unsafe {
            texte(regle.Grouping()) == GROUPE
                && texte(regle.Name()) == cible.nom
                && meme_chemin(&texte(regle.ApplicationName()), &cible.programme)
        };
        if correspond {
            retirer_regle(r, &regle)?;
        }
    }
    Ok(())
}

/// Retire les règles du groupe (droits d'administrateur). Idempotente. Rend le nombre retiré.
pub fn retirer() -> Result<usize, String> {
    let _com = Com::initialiser()?;
    let politique = politique()?;
    // SAFETY: objet COM valide.
    let r = unsafe { politique.Rules() }.map_err(|e| format!("règles : {e}"))?;
    retirer_avec(&r, &[])
}

/// Règles du groupe, et autres règles qui visent ces programmes, décrites (essais,
/// diagnostic). Lisible sans droits d'administrateur.
pub fn decrire(programmes: &[&Path]) -> Result<Vec<String>, String> {
    let _com = Com::initialiser()?;
    let politique = politique()?;
    // SAFETY: objet COM valide.
    let r = unsafe { politique.Rules() }.map_err(|e| format!("règles : {e}"))?;
    let mut lignes = Vec::new();
    for regle in toutes(&r)? {
        let Some(du_groupe) = concernee(&regle, programmes) else {
            continue;
        };
        // SAFETY: objet COM valide ; lectures seules.
        unsafe {
            let (nom, programme) = (texte(regle.Name()), texte(regle.ApplicationName()));
            let protocole = match regle.Protocol().unwrap_or(0) {
                6 => "TCP",
                17 => "UDP",
                _ => "autre",
            };
            let action = if regle.Action().is_ok_and(|a| a == NET_FW_ACTION_ALLOW) {
                "autorise"
            } else {
                "bloque"
            };
            let fichier = Path::new(&programme)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            lignes.push(format!(
                "{} : {action} {protocole} {} depuis {} ({fichier}, profils {:#x}, {}){}",
                if du_groupe {
                    nom
                } else {
                    format!("Hors du groupe (invite du pare-feu ?) « {nom} »")
                },
                texte(regle.LocalPorts()),
                texte(regle.RemoteAddresses()),
                regle.Profiles().unwrap_or(0),
                if regle.Enabled().is_ok_and(|e| e.as_bool()) {
                    "active"
                } else {
                    "inactive"
                },
                if regle.Direction().is_ok_and(|d| d == NET_FW_RULE_DIR_IN) {
                    ""
                } else {
                    ", sortante"
                }
            ));
        }
    }
    Ok(lignes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programmes(base: u16) -> Programmes {
        Programmes {
            moteur: PathBuf::from(r"C:\Program Files\Accio PC\moteur\moteur.exe"),
            compagnon: PathBuf::from(r"C:\Program Files\Accio PC\accio-pc.exe"),
            pont: PathBuf::from(r"C:\Program Files\Accio PC\accio-pc-reseau.exe"),
            base,
        }
    }

    #[test]
    fn ports_du_moteur_jamais_son_administration() {
        let r = regles(&programmes(48989)).expect("règles");
        let ports = |nom: &str| {
            r.iter()
                .find(|x| x.nom.contains(nom))
                .and_then(|x| x.ports.clone())
                .unwrap_or_default()
        };
        assert_eq!(ports("streaming (TCP)"), "48984,48989,49010");
        assert_eq!(ports("streaming (UDP)"), "48998,48999,49000,49002");
        assert_eq!(ports("collage"), "48986");
        let tous: Vec<&str> = r
            .iter()
            .filter_map(|x| x.ports.as_deref())
            .flat_map(|p| p.split(','))
            .collect();
        assert!(
            !tous.contains(&"48990"),
            "administration ouverte : {tous:?}"
        );
        let pont = r
            .iter()
            .find(|x| x.nom.contains("accès partout"))
            .expect("pont");
        assert!(pont.ports.is_none() && !pont.local && pont.protocole == Protocole::Udp);
        assert!(
            r.iter()
                .filter(|x| x.nom.contains("streaming") || x.nom.contains("collage"))
                .all(|x| x.local)
        );
        assert!(r.iter().all(|x| x.nom.starts_with("Accio PC - ")));
    }

    #[test]
    fn port_de_base_invalide() {
        assert!(regles(&programmes(2)).is_err());
        assert!(regles(&programmes(65530)).is_err());
    }

    #[test]
    fn natif_limite_au_media_mdns_et_canal_sans_administration() {
        let p = programmes(48989);
        let r = regles_natives(&p).unwrap();
        assert_eq!(r.len(), 3);
        let media: Vec<_> = r.iter().filter(|r| r.programme == p.moteur).collect();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0].protocole, Protocole::Udp);
        assert_eq!(media[0].ports.as_deref(), Some("48998,5353"));
        assert!(media[0].local);
        let canal = r.iter().find(|r| r.programme == p.compagnon).unwrap();
        assert_eq!(canal.ports.as_deref(), Some("48986"));
        assert!(canal.local);
        assert_eq!(regles_installation_natives(&p, true).unwrap().len(), 2);
        assert!(regles_natives(&programmes(65530)).is_err());
    }

    #[test]
    fn reparation_native_conserve_les_noms_du_socle_et_du_collage() -> Result<(), String> {
        let p = programmes(48989);
        let regles = regles_du_service(&p, true)?;
        assert_eq!(regles.len(), 3);
        assert_eq!(regles[0].nom, "Accio PC - socle - 1");
        assert_eq!(regles[1].nom, "Accio PC - socle - 2");
        assert_eq!(regles[2].nom, regle_collage(&p.compagnon, p.base)?.nom);
        Ok(())
    }

    #[test]
    #[ignore = "lecture seule des règles d’une version installée"]
    fn verifier_regles_du_socle_actif() -> Result<(), String> {
        let dossier = std::env::var_os("ACCIO_VERSION_ACTIVE")
            .map(std::path::PathBuf::from)
            .ok_or("Version absente")?;
        let p = Programmes {
            moteur: dossier.join("engine").join("punktfunk-host.exe"),
            compagnon: dossier.join("accio-pc.exe"),
            pont: dossier.join("accio-pc-reseau.exe"),
            base: std::env::var("ACCIO_PORT_BASE")
                .map_err(|e| e.to_string())?
                .parse::<u16>()
                .map_err(|e| e.to_string())?,
        };
        let regles = regles_du_service(&p, true)?;
        assert!(presentes_precises(&regles)?);
        Ok(())
    }

    /// Lecture seule : marche sans droits d'administrateur
    #[test]
    fn lecture_des_regles() {
        let p = programmes(48989);
        decrire(&[&p.moteur]).expect("lecture du pare-feu");
    }
}
