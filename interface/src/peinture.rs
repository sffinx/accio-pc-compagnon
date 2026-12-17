//! Surfaces partagées par le compagnon et l’installateur.
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer, SharedString};

pub(crate) fn installer(palette: crate::Palette<'_>) {
    palette.on_halo(halo);
    palette.on_contour(contour);
}

// Un seul tracé anticrénelé. Le demi-trait reste à l’intérieur de la surface.
fn contour(largeur: f32, hauteur: f32, rayon: f32, epaisseur: f32) -> SharedString {
    let marge = epaisseur * 0.5;
    let r = (rayon.min(largeur.min(hauteur) * 0.5) - marge).max(0.0);
    let x = largeur - marge;
    let y = hauteur - marge;
    let a = marge + r;
    let b = x - r;
    let c = y - r;
    format!("M{a} {marge}H{b}A{r} {r} 0 0 1 {x} {a}V{c}A{r} {r} 0 0 1 {b} {y}H{a}A{r} {r} 0 0 1 {marge} {c}V{a}A{r} {r} 0 0 1 {a} {marge}Z").into()
}

fn fondu(distance: f32) -> f32 {
    let t = distance.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// La charte exprime les positions en fraction du rayon jusqu’au coin du carré.
// Le bord haut d’une zone défilante peut traverser ce carré. Y ramener doucement
// la couverture à zéro sans déplacer le centre ni étirer la lueur.
fn halo(cote: i32, haut: i32, centre: Color, milieu: Color, fin: f32, fond: Color) -> Image {
    if cote <= 0 || centre.alpha() == 0 {
        return Image::default();
    }
    let n = cote as u32;
    let mut image = SharedPixelBuffer::<Rgba8Pixel>::new(n, n);
    let pixels = image.make_mut_slice();
    let rayon = 0.5 * n as f32;
    let inv = std::f32::consts::FRAC_1_SQRT_2 / rayon;
    let mut profil = [0.0; 4097];
    for (i, valeur) in profil.iter_mut().enumerate() {
        let t = i as f32 / 4096.0 * fin;
        let a = centre.alpha() as f32;
        let b = milieu.alpha() as f32;
        *valeur = if b == 0.0 {
            a * (1.0 - t / fin)
        } else if t <= 0.34 {
            a + (b - a) * (t / 0.34)
        } else {
            b * (1.0 - (t - 0.34) / (fin - 0.34))
        };
    }
    for (y, ligne) in pixels.chunks_exact_mut(n as usize).enumerate() {
        let dy = y as f32 + 0.5 - rayon;
        let bord = fondu((dy + haut as f32) / (rayon * 0.32));
        if bord == 0.0 {
            continue;
        }
        for (x, pixel) in ligne.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - rayon;
            let t = (dx * dx + dy * dy).sqrt() * inv;
            if t >= fin {
                continue;
            }
            let a = profil[(t * (4096.0 / fin) + 0.5) as usize] * bord;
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
