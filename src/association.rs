//! Association d'un appareil par QR code (version 3).
//!
//! Le compagnon affiche un QR code ; l'appareil le lit, demande l'appairage au moteur, puis
//! prouve sur le canal hybride qu'il a vu ce QR code. Personne n'a rien à recopier.
//!
//! Contenu, en majuscules pour le mode alphanumérique du QR code, le plus compact :
//!
//! `ACCIO:3:<secret>:<empreinte>:<adresse>[:<port>]`
//!
//! - secret : 80 bits aléatoires, base 32 (16 caractères). Il ne circule jamais : les deux côtés
//!   tirent de ce texte la clé d'association ([`accio_pc_securite::association`], Argon2id), puis
//!   de cette clé le nom de la demande d'appairage au moteur et les preuves échangées sur le canal.
//! - empreinte : 128 premiers bits du SHA-256 du certificat du moteur, base 32 (26 caractères).
//!   L'appareil reconnaît ce PC dès le premier échange ; elle sale aussi la clé d'association.
//! - adresse : IPv4 du PC sur le réseau local, en hexadécimal (8 caractères).
//! - port : seulement s'il diffère de [`PORT_DEFAUT`].
//!
//! Le PC n'approuve la demande d'appairage qu'après la preuve de l'appareil sur le canal, liée à
//! la connexion et au certificat qui y est présenté ; l'appareil n'accepte le PC qu'après la
//! preuve du PC sur la même connexion. Échange exact : `docs/collage.md`.
//!
//! Tout tient dans un QR code de version 6 (41 × 41 modules) au niveau de correction H, ce qui
//! laisse la place de la flamme au centre.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use accio_pc_securite::association::{Cle, SECRET};
use qrcode::{Color, EcLevel, QrCode, Version};

/// Port de base du moteur d'Accio PC (l'appareil le suppose s'il n'est pas dans le QR code)
pub const PORT_DEFAUT: u16 = 48989;

/// Version maximale du QR code : au-delà, un repère d'alignement tombe au centre, sous la flamme
const VERSION_MAX: i16 = 6;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Association en attente de l'appareil, partagée entre le service et le canal
pub struct EnCours {
    cle: Cle,
    nom: String,
    annulee: AtomicBool,
    echecs: AtomicU32,
}

impl EnCours {
    /// Tire la clé d'association du secret (texte du QR code ou du code manuel) et de
    /// l'empreinte du PC
    pub fn nouvelle(secret: &str, empreinte_pc: &[u8; 32]) -> Result<Self, String> {
        let cle = Cle::deriver(secret.as_bytes(), &empreinte_pc[..16])?;
        let nom = base32(&cle.nom());
        Ok(Self {
            cle,
            nom,
            annulee: AtomicBool::new(false),
            echecs: AtomicU32::new(0),
        })
    }

    pub fn cle(&self) -> &Cle {
        &self.cle
    }

    /// Nom que porte la demande d'appairage de l'appareil (16 caractères en base 32)
    pub fn nom_demande(&self) -> &str {
        &self.nom
    }

    pub fn annuler(&self) {
        self.annulee.store(true, Ordering::Release);
    }

    pub fn annulee(&self) -> bool {
        self.annulee.load(Ordering::Acquire)
    }

    /// Compte une preuve fausse et rend le total
    pub fn echec(&self) -> u32 {
        self.echecs.fetch_add(1, Ordering::AcqRel).saturating_add(1)
    }
}

pub struct Association {
    secret: String,
    en_cours: Arc<EnCours>,
    contenu: String,
}

impl Association {
    pub fn nouvelle(empreinte: &[u8; 32], adresse: Ipv4Addr, port: u16) -> Result<Self, String> {
        let secret = base32(&aleatoire::<SECRET>()?);
        let en_cours = Arc::new(EnCours::nouvelle(&secret, empreinte)?);
        let mut contenu = format!(
            "ACCIO:3:{secret}:{}:{:08X}",
            base32(&empreinte[..16]),
            u32::from(adresse)
        );
        if port != PORT_DEFAUT {
            let _ = write!(contenu, ":{port}");
        }
        Ok(Self {
            secret,
            en_cours,
            contenu,
        })
    }

    /// Secret du QR code, que reçoit aussi l'appareil qui prouve le code manuel
    pub fn secret(&self) -> &str {
        &self.secret
    }

    pub fn en_cours(&self) -> Arc<EnCours> {
        Arc::clone(&self.en_cours)
    }

    pub fn contenu(&self) -> &str {
        &self.contenu
    }

    /// QR code pointillé, flamme au centre. Repères des coins et d'alignement carrés et pleins :
    /// arrondis, ils empêchent des lecteurs courants de trouver le code (essais du 2026-12-01).
    pub fn qr_svg(&self) -> Result<String, String> {
        let qr = QrCode::with_error_correction_level(self.contenu.as_bytes(), EcLevel::H)
            .map_err(|e| format!("QR code impossible : {e:?}"))?;
        match qr.version() {
            Version::Normal(v) if v <= VERSION_MAX => {}
            v => {
                return Err(format!(
                    "contenu trop long pour un QR code avec flamme ({v:?})"
                ));
            }
        }
        Ok(dessiner(&qr))
    }
}

/// Adresse IPv4 par laquelle ce PC sort sur son réseau. Aucun paquet n'est envoyé : relier un
/// socket UDP fait seulement choisir la route au système.
pub fn adresse_locale() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(a) if !a.is_unspecified() && !a.is_loopback() => Some(a),
        _ => None,
    }
}

fn aleatoire<const N: usize>() -> Result<[u8; N], String> {
    let mut octets = [0u8; N];
    getrandom::fill(&mut octets).map_err(|e| format!("aléa du système indisponible : {e}"))?;
    Ok(octets)
}

/// Base 32 (RFC 4648), sans remplissage : ni 0, ni 1, ni 8, ni 9, donc pas de confusion avec O, I
fn base32(octets: &[u8]) -> String {
    let mut sortie = String::with_capacity(octets.len().div_ceil(5) * 8);
    let (mut tampon, mut bits) = (0u32, 0u32);
    for &o in octets {
        tampon = (tampon << 8) | u32::from(o);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            sortie.push(BASE32[((tampon >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        sortie.push(BASE32[((tampon << (5 - bits)) & 31) as usize] as char);
    }
    sortie
}

const FLAMME: &str = "M512 330C556 410 636 456 636 580C636 672 580 740 512 740C444 740 388 672 388 580C388 500 428 466 452 418C464 470 486 494 504 496C494 444 488 386 512 330Z";
const COEUR: &str = "M512 500C540 546 572 572 572 630C572 680 545 712 512 712C479 712 452 680 452 632C452 588 486 560 512 500Z";
const ENCRE: &str = "#0F1512";
const FLAMME_COULEUR: &str = "#02985F";
const COEUR_COULEUR: &str = "#B5EECB";

fn dessiner(qr: &QrCode) -> String {
    let n = qr.width();
    let marge = 4;
    let taille = n + 2 * marge;
    // Coins : repères, séparateurs et informations de format
    let coin = |x: usize, y: usize| (y < 9 && (x < 9 || x + 8 >= n)) || (x < 9 && y + 8 >= n);
    // Centre réservé à la flamme : environ 27 % du côté (7 % de la surface), toujours impair
    let logo = ((n as f64 * 0.27).round() as usize) | 1;
    let debut_logo = (n - logo) / 2;
    let dans_logo = |x: usize, y: usize| {
        (debut_logo..debut_logo + logo).contains(&x) && (debut_logo..debut_logo + logo).contains(&y)
    };

    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {taille} {taille}\"><rect width=\"{taille}\" height=\"{taille}\" fill=\"#fff\"/><g fill=\"{ENCRE}\">"
    );
    for y in 0..n {
        for x in 0..n {
            if qr[(x, y)] != Color::Dark || coin(x, y) {
                continue;
            }
            let fonction = qr.is_functional(x, y);
            if dans_logo(x, y) && !fonction {
                continue;
            }
            let (px, py) = (x + marge, y + marge);
            if fonction && x != 6 && y != 6 {
                // Repère d'alignement : carré plein
                let _ = write!(
                    svg,
                    "<rect x=\"{px}\" y=\"{py}\" width=\"1\" height=\"1\"/>"
                );
            } else {
                let _ = write!(svg, "<circle cx=\"{px}.5\" cy=\"{py}.5\" r=\".36\"/>");
            }
        }
    }
    // Les modules des coins hors repères (format, séparateurs) gardent leur point
    for y in 0..n {
        for x in 0..n {
            let repere = (y < 7 && (x < 7 || x + 7 >= n)) || (x < 7 && y + 7 >= n);
            if coin(x, y) && !repere && qr[(x, y)] == Color::Dark {
                let _ = write!(
                    svg,
                    "<circle cx=\"{}.5\" cy=\"{}.5\" r=\".36\"/>",
                    x + marge,
                    y + marge
                );
            }
        }
    }
    for (x, y) in [(0, 0), (n - 7, 0), (0, n - 7)] {
        let (px, py) = (x + marge, y + marge);
        let _ = write!(
            svg,
            "<path fill-rule=\"evenodd\" d=\"M{px} {py}h7v7h-7zM{} {}v5h5v-5z\"/><rect x=\"{}\" y=\"{}\" width=\"3\" height=\"3\"/>",
            px + 1,
            py + 1,
            px + 2,
            py + 2
        );
    }
    let centre = taille as f64 / 2.0;
    let hauteur = logo as f64 * 0.76;
    let largeur = hauteur * 264.0 / 430.0;
    let _ = write!(
        svg,
        "</g><svg x=\"{:.3}\" y=\"{:.3}\" width=\"{largeur:.3}\" height=\"{hauteur:.3}\" viewBox=\"380 320 264 430\"><path d=\"{FLAMME}\" fill=\"{FLAMME_COULEUR}\"/><path d=\"{COEUR}\" fill=\"{COEUR_COULEUR}\"/></svg></svg>",
        centre - largeur / 2.0,
        centre - hauteur / 2.0
    );
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_comme_la_rfc() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"fooba"), "MZXW6YTB");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
    }

    #[test]
    fn contenu_et_qr_code_version_6() {
        let a = Association::nouvelle(&[7u8; 32], Ipv4Addr::new(192, 168, 1, 10), 51989)
            .expect("association");
        let c = a.contenu();
        assert!(c.starts_with("ACCIO:3:"));
        assert!(c.ends_with(":C0A8010A:51989"));
        assert_eq!(c.split(':').count(), 6);
        assert_eq!(a.secret().len(), 16);
        assert!(c.contains(a.secret()));
        // Le nom de la demande ne révèle pas le secret
        let nom = a.en_cours().nom_demande().to_owned();
        assert_eq!(nom.len(), 16);
        assert!(!c.contains(&nom));
        // Mode alphanumérique : majuscules, chiffres et deux-points seulement
        assert!(
            c.chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == ':')
        );
        let svg = a.qr_svg().expect("QR code");
        assert!(svg.starts_with("<svg") && svg.contains("viewBox=\"380 320 264 430\""));
    }

    #[test]
    fn port_par_defaut_omis() {
        let a = Association::nouvelle(&[0u8; 32], Ipv4Addr::new(10, 0, 0, 5), PORT_DEFAUT)
            .expect("association");
        assert!(a.contenu().ends_with(":0A000005"));
    }

    #[test]
    fn deux_associations_ne_se_ressemblent_pas() {
        let a = Association::nouvelle(&[0u8; 32], Ipv4Addr::LOCALHOST, PORT_DEFAUT).expect("a");
        let b = Association::nouvelle(&[0u8; 32], Ipv4Addr::LOCALHOST, PORT_DEFAUT).expect("b");
        assert_ne!(a.secret(), b.secret());
        assert_ne!(a.en_cours().nom_demande(), b.en_cours().nom_demande());
    }

    /// Le même secret pour un autre PC donne une autre clé, donc un autre nom de demande.
    #[test]
    fn nom_lie_au_secret_et_au_pc() {
        let a = EnCours::nouvelle("ABCDEFGHIJKLMNOP", &[1; 32]).expect("a");
        let b = EnCours::nouvelle("ABCDEFGHIJKLMNOP", &[1; 32]).expect("b");
        let c = EnCours::nouvelle("ABCDEFGHIJKLMNOP", &[2; 32]).expect("c");
        assert_eq!(a.nom_demande(), b.nom_demande());
        assert_ne!(a.nom_demande(), c.nom_demande());
        assert_eq!(a.echec(), 1);
        assert_eq!(a.echec(), 2);
        assert!(!a.annulee());
        a.annuler();
        assert!(a.annulee());
    }
}
