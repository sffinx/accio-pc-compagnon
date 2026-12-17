//! Surfaces partagées par le compagnon et l’installateur.
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

pub(crate) fn installer(palette: crate::Palette<'_>) {
    palette.on_halo(halo);
    palette.on_surface(surface);
}

// Le moteur logiciel dessine un Path dans le rectangle englobant des zones
// sales. Entre deux zones disjointes il mélange alors deux fois les pixels
// translucides. Les images respectent chaque intervalle de la zone à repeindre.
// Cette surface n’est calculée que lorsque la géométrie ou les couleurs changent.
fn surface(largeur: i32, hauteur: i32, rayon: f32, filet: f32, fond: Color, bord: Color) -> Image {
    if largeur <= 0 || hauteur <= 0 {
        return Image::default();
    }
    let (w, h) = (largeur as usize, hauteur as usize);
    let r = rayon.min(w.min(h) as f32 * 0.5);
    let mut image = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
    let pixels = image.make_mut_slice();
    // Couverture sur un pixel physique. Le filet recouvre le fond, pas une
    // seconde couche entière aux bords. La sortie est déjà prémultipliée.
    let couleur = |d: f32| {
        let couverture = (d + 0.5).clamp(0.0, 1.0);
        let interieur = (d + 0.5 - filet).clamp(0.0, 1.0);
        let b = (couverture - interieur) * bord.alpha() as f32 / 255.0;
        let f = (couverture - b) * fond.alpha() as f32 / 255.0;
        let canal = |a: u8, c: u8| (a as f32 * f + c as f32 * b).round() as u8;
        Rgba8Pixel::new(
            canal(fond.red(), bord.red()),
            canal(fond.green(), bord.green()),
            canal(fond.blue(), bord.blue()),
            ((b + f) * 255.0).round() as u8,
        )
    };
    let coin = (r.max(filet).ceil() as usize).min(w / 2);
    // Calculer une seule fois les coins et répliquer les lignes droites.
    let bande = (r.max(filet).ceil() as usize).min(h / 2);
    for y in 0..h.div_ceil(2) {
        if y > bande {
            pixels.copy_within(bande * w..(bande + 1) * w, y * w);
        } else {
            let py = y as f32 + 0.5;
            let ligne = &mut pixels[y * w..(y + 1) * w];
            ligne[coin..w - coin].fill(couleur(py));
            for x in 0..coin {
                let px = x as f32 + 0.5;
                let d = if px < r && py < r {
                    r - ((r - px) * (r - px) + (r - py) * (r - py)).sqrt()
                } else {
                    px.min(py)
                };
                ligne[x] = couleur(d);
                ligne[w - 1 - x] = ligne[x];
            }
        }
        pixels.copy_within(y * w..(y + 1) * w, (h - y - 1) * w);
    }
    Image::from_rgba8_premultiplied(image)
}

// Le halo suit une distance radiale continue, jusque sous le titre.
// Si l’espace manque au-dessus du feu, le rayon vertical se termine au bord
// de la fenêtre. Aucun masque horizontal ne vient couper les isocouleurs.
fn halo(cote: i32, haut: i32, centre: Color, milieu: Color, fin: f32, fond: Color) -> Image {
    if cote <= 0 || haut <= 0 || centre.alpha() == 0 {
        return Image::default();
    }
    let n = cote as u32;
    let mut image = SharedPixelBuffer::<Rgba8Pixel>::new(n, n);
    let pixels = image.make_mut_slice();
    let rayon = 0.5 * n as f32;
    let inv = std::f32::consts::FRAC_1_SQRT_2 / rayon;
    let portee = fin / inv;
    let nord = (haut as f32).min(portee);
    // Quand le défilement emporte le feu, la lumière s’éteint progressivement
    // sur la dernière demi-hauteur du foyer, sans barre au bord de la fenêtre.
    let visible = (haut as f32 / (rayon * 0.25)).min(1.0);
    let force = visible * visible * (3.0 - 2.0 * visible);
    let mut profil = [0.0; 4097];
    for (i, valeur) in profil.iter_mut().enumerate() {
        let t = i as f32 / 4096.0 * fin;
        let a = centre.alpha() as f32 * force;
        let b = milieu.alpha() as f32 * force;
        *valeur = if b == 0.0 {
            let u = 1.0 - t / fin;
            a * u * u * (2.0 - u)
        } else if t <= 0.34 {
            a + (b - a) * (t / 0.34)
        } else {
            let u = (fin - t) / (fin - 0.34);
            // Raccord de pente nulle au fond et de même pente qu’au milieu.
            let pente = ((a - b) / 0.34) * (fin - 0.34) / b;
            b * u * u * ((3.0 - pente) + (pente - 2.0) * u)
        };
    }
    for (y, ligne) in pixels.chunks_exact_mut(n as usize).enumerate() {
        let dy = y as f32 + 0.5 - rayon;
        if dy <= -(haut as f32) {
            continue;
        }
        let dy = if dy < 0.0 { dy * portee / nord } else { dy };
        for (x, pixel) in ligne.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - rayon;
            let t = (dx * dx + dy * dy).sqrt() * inv;
            if t >= fin {
                continue;
            }
            let a = profil[(t * (4096.0 / fin) + 0.5) as usize];
            // Phase spatiale fixe, commune à iOS. Pas de scintillement à chaque respiration.
            let phase = (4398 * x + 383 * y) & 65535;
            let seuil = (((phase * 13563) >> 16) & 255) as f32 / 256.0;
            let alpha = (a + seuil) as u8;
            // Le compositeur logiciel tronque le fond après multiplication par 1-alpha.
            // Quantifier la couleur finale puis soustraire sa contribution exacte.
            let canal = |teinte: u8, base: u8| {
                let v = base as f32 + (teinte as f32 - base as f32) * (a / 255.0);
                let reste = (base as u16 * (255 - alpha) as u16 / 255) as u8;
                ((v + seuil) as u8).saturating_sub(reste).min(alpha)
            };
            *pixel = Rgba8Pixel::new(
                canal(centre.red(), fond.red()),
                canal(centre.green(), fond.green()),
                canal(centre.blue(), fond.blue()),
                alpha,
            );
        }
    }
    Image::from_rgba8_premultiplied(image)
}
