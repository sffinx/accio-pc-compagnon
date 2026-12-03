//! Plage de ports du compagnon : une base libre choisie au premier démarrage, puis gardée.
//!
//! Le moteur, le collage, le pont réseau, le pare-feu et le QR code (champ port) utilisent tous
//! la même base. Écarts depuis la base (ceux du moteur de streaming) :
//! - TCP : − 5, − 3 (collage), 0, + 1 (administration du moteur, réservée au PC), + 21 ;
//! - UDP : + 9, + 10, + 11, + 13.
//!
//! Un autre logiciel de streaming peut occuper n'importe quelle plage (sur ce PC de
//! développement, le profil personnel prend 48984-49010). La première base dont **tous** les
//! ports sont libres est retenue, parmi 48989, 48889, 48789… jusqu'à 40089 : tout reste sous la
//! plage dynamique de Windows (49152 et plus), où le système choisit les ports de sortie.
//!
//! Un port est pris s'il est dans les tables du système (TCP en écoute, UDP ouverts, IPv4 et
//! IPv6), ou s'il ne s'ouvre pas sur la boucle locale (port réservé par Windows : Hyper-V,
//! WSL). Aucun port n'est ouvert sur le réseau pour le savoir : une écoute sur toutes les
//! adresses fait apparaître l'invite du pare-feu pour un programme lancé par l'utilisateur, et
//! l'annuler crée des règles de blocage (constaté le 2026-12-03 avec `essai-ports`).
//!
//! La base est gardée (`ports.json`) : l'appli iPhone la connaît par le QR code. Une fois choisie,
//! elle ne change plus, même si le moteur l'occupe déjà à un redémarrage du service.

use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::path::Path;

use serde::{Deserialize, Serialize};

pub use crate::association::PORT_DEFAUT;

/// Écarts TCP depuis la base
pub const ECARTS_TCP: [i32; 5] = [-5, -3, 0, 1, 21];
/// Écarts UDP depuis la base
pub const ECARTS_UDP: [i32; 4] = [9, 10, 11, 13];
/// Écart de l'administration du moteur : jamais ouverte au réseau
pub const ECART_ADMINISTRATION: i32 = 1;

const FICHIER: &str = "ports.json";

#[derive(Serialize, Deserialize)]
struct Garde {
    base: u16,
}

/// Port à `ecart` de `base`, s'il existe
pub fn port(base: u16, ecart: i32) -> Option<u16> {
    u16::try_from(i32::from(base) + ecart)
        .ok()
        .filter(|&p| p >= 1024)
}

/// Bases essayées, dans l'ordre
pub fn candidates() -> impl Iterator<Item = u16> {
    (0..90u16).map(|k| PORT_DEFAUT - 100 * k)
}

/// Ports pris (ou réservés) de cette base, décrits (« TCP 48984 ») ; vide si tous sont libres
pub fn pris(base: u16) -> Vec<String> {
    pris_avec(base, &ouverts())
}

fn pris_avec(base: u16, ouverts: &Ouverts) -> Vec<String> {
    let mut pris = Vec::new();
    for e in ECARTS_TCP {
        match port(base, e) {
            Some(p)
                if !ouverts.tcp.contains(&p)
                    && TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).is_ok() => {}
            Some(p) => pris.push(format!("TCP {p}")),
            None => pris.push(format!("TCP base {base} {e:+}")),
        }
    }
    for e in ECARTS_UDP {
        match port(base, e) {
            Some(p)
                if !ouverts.udp.contains(&p)
                    && UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).is_ok() => {}
            Some(p) => pris.push(format!("UDP {p}")),
            None => pris.push(format!("UDP base {base} {e:+}")),
        }
    }
    pris
}

/// Première base libre
pub fn choisir() -> Option<u16> {
    let o = ouverts();
    candidates().find(|&b| pris_avec(b, &o).is_empty())
}

/// Ports TCP en écoute et UDP ouverts sur ce PC, toutes adresses, IPv4 et IPv6
#[derive(Default)]
struct Ouverts {
    tcp: Vec<u16>,
    udp: Vec<u16>,
}

#[cfg(not(windows))]
fn ouverts() -> Ouverts {
    Ouverts::default()
}

#[cfg(windows)]
fn ouverts() -> Ouverts {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        UDP_TABLE_OWNER_PID,
    };
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    let port = |p: u32| u16::from_be((p & 0xFFFF) as u16);
    let mut o = Ouverts::default();
    // SAFETY: lignes lues dans un tableau rendu par Windows, à leur taille (voir `lignes`).
    unsafe {
        let tcp4 = lignes::<MIB_TCPROW_OWNER_PID>(|t, n| {
            GetExtendedTcpTable(t, n, false, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0)
        });
        let tcp6 = lignes::<MIB_TCP6ROW_OWNER_PID>(|t, n| {
            GetExtendedTcpTable(t, n, false, AF_INET6, TCP_TABLE_OWNER_PID_LISTENER, 0)
        });
        let udp4 = lignes::<MIB_UDPROW_OWNER_PID>(|t, n| {
            GetExtendedUdpTable(t, n, false, AF_INET, UDP_TABLE_OWNER_PID, 0)
        });
        let udp6 = lignes::<MIB_UDP6ROW_OWNER_PID>(|t, n| {
            GetExtendedUdpTable(t, n, false, AF_INET6, UDP_TABLE_OWNER_PID, 0)
        });
        o.tcp.extend(tcp4.iter().map(|l| port(l.dwLocalPort)));
        o.tcp.extend(tcp6.iter().map(|l| port(l.dwLocalPort)));
        o.udp.extend(udp4.iter().map(|l| port(l.dwLocalPort)));
        o.udp.extend(udp6.iter().map(|l| port(l.dwLocalPort)));
    }
    o
}

/// Lignes d'une table d'IP Helper (`nombre: u32` puis les lignes) ; vide si illisible
///
/// # Safety
/// `T` doit être le type de ligne de la table que rend `lire`.
#[cfg(windows)]
unsafe fn lignes<T: Copy>(
    lire: impl Fn(Option<*mut core::ffi::c_void>, *mut u32) -> u32,
) -> Vec<T> {
    let mut taille = 0u32;
    for _ in 0..5 {
        // Tampon de u64 : aligné pour les lignes (champs de 4 octets au plus)
        let mut tampon = vec![0u64; (taille as usize).div_ceil(8).max(1)];
        let r = lire(Some(tampon.as_mut_ptr().cast()), &mut taille);
        if r == 122 {
            continue; // ERROR_INSUFFICIENT_BUFFER : la table a grandi, `taille` est à jour
        }
        if r != 0 {
            return Vec::new();
        }
        let octets = tampon.as_ptr().cast::<u8>();
        // SAFETY: la table commence par son nombre de lignes, suivi des lignes (décalage 4,
        // alignement de 4 octets pour ces structures), dans le tampon rempli par Windows.
        let n = unsafe { std::ptr::read_unaligned(octets.cast::<u32>()) } as usize;
        let place = (tampon.len() * 8).saturating_sub(4) / size_of::<T>();
        return (0..n.min(place))
            .map(|i| {
                // SAFETY: ligne i, dans les limites vérifiées ci-dessus.
                unsafe { std::ptr::read_unaligned(octets.add(4 + i * size_of::<T>()).cast::<T>()) }
            })
            .collect();
    }
    Vec::new()
}

/// La base gardée dans `dossier`, sinon une base libre choisie et gardée. Rend aussi vrai si
/// elle vient d'être choisie.
pub fn base(dossier: &Path) -> Result<(u16, bool), String> {
    let chemin = dossier.join(FICHIER);
    if let Ok(texte) = std::fs::read_to_string(&chemin)
        && let Ok(g) = serde_json::from_str::<Garde>(&texte)
        && port(g.base, -5).is_some()
        && port(g.base, 21).is_some()
    {
        return Ok((g.base, false));
    }
    let base = choisir().ok_or("aucune plage de ports libre entre 40084 et 49010")?;
    crate::ecran_session::ecrire_json(&chemin, &Garde { base })?;
    Ok((base, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Les essais ouvrent des ports de la même base : un à la fois
    static PORTS: Mutex<()> = Mutex::new(());

    #[test]
    fn candidates_sous_la_plage_dynamique() {
        let c: Vec<u16> = candidates().collect();
        assert_eq!(c.first(), Some(&48989));
        assert_eq!(c.last(), Some(&40089));
        assert!(c.iter().all(|&b| b + 21 < 49152 && b - 5 >= 1024));
    }

    #[test]
    fn port_occupe_detecte_et_base_suivante() {
        let _seul = PORTS.lock().expect("verrou");
        // Une base de la liste dont un port UDP est pris par cet essai
        let base = candidates()
            .find(|&b| pris(b).is_empty())
            .expect("une base libre");
        let p = port(base, 11).expect("port");
        let _occupe = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).expect("bind");
        assert!(pris(base).contains(&format!("UDP {p}")));
        let p = port(base, -3).expect("port");
        let _occupe_tcp =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, p)).expect("bind");
        assert!(pris(base).contains(&format!("TCP {p}")));
        assert_ne!(choisir(), Some(base));
    }

    /// Un port en écoute sur toutes les adresses est vu par les tables du système (le service,
    /// en session 0, ne déclenche aucune invite du pare-feu)
    #[cfg(windows)]
    #[test]
    fn port_en_ecoute_vu_par_les_tables() {
        let _seul = PORTS.lock().expect("verrou");
        let l = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let p = l.local_addr().expect("adresse").port();
        assert!(ouverts().tcp.contains(&p));
        let u = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let p = u.local_addr().expect("adresse").port();
        assert!(ouverts().udp.contains(&p));
    }

    #[test]
    fn base_gardee() {
        let _seul = PORTS.lock().expect("verrou");
        let d = std::env::temp_dir().join(format!("accio-ports-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        let (b, choisie) = base(&d).expect("base");
        assert!(choisie && pris(b).is_empty());
        // Même occupée ensuite (par le moteur), elle reste la même
        let _occupe = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, b)).expect("bind");
        assert_eq!(base(&d).expect("base"), (b, false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ecarts_du_pare_feu_sans_administration() {
        assert!(ECARTS_TCP.contains(&ECART_ADMINISTRATION));
        assert_eq!(port(48989, -5), Some(48984));
        assert_eq!(port(1030, -10), None);
        assert_eq!(port(65530, 21), None);
    }
}
