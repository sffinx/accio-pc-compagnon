//! Projection ponctuelle du bureau sur les surfaces disponibles pendant la session.
//! Les positions du Shell sont relatives à la vue du bureau virtuel.
use super::{Bureau, Ecran, Position};
use std::collections::{BTreeMap, BTreeSet};

type Rect = [i32; 4];

fn origine(b: &Bureau) -> Position {
    std::array::from_fn(|i| b.ecrans.iter().map(|e| e.cadre[i]).min().unwrap_or(0))
}

fn zone(e: &Ecran, origine: Position) -> Rect {
    std::array::from_fn(|i| e.travail[i] - origine[i % 2])
}

fn contient(r: Rect, p: Position) -> bool {
    (0..2).all(|i| (r[i]..r[i + 2]).contains(&p[i]))
}

fn principal(b: &Bureau) -> Result<&Ecran, String> {
    b.ecrans
        .iter()
        .find(|e| e.principal)
        .ok_or_else(|| "Écran principal indisponible".into())
}

fn dimensions(r: Rect, pas: Position) -> Position {
    std::array::from_fn(|i| ((r[i + 2] - r[i]) / pas[i]).max(1))
}

fn case(p: Position, r: Rect, pas: Position) -> Position {
    let n = dimensions(r, pas);
    std::array::from_fn(|i| ((p[i] - r[i]) / pas[i]).clamp(0, n[i] - 1))
}

// Conserver les lignes contiguës et les bords. Seuls les vides se dilatent
// ou se resserrent. Si les lignes occupées ne tiennent plus, réserver les
// deux bords puis résoudre les collisions dans le plan, jamais par nom.
fn axe(indices: &BTreeSet<i32>, avant: i32, apres: i32) -> BTreeMap<i32, i32> {
    let nb = indices.len() as i32;
    indices
        .iter()
        .enumerate()
        .map(|(i, &ancien)| {
            let rang = i as i32;
            let nouveau = if nb > apres {
                proportion(ancien, avant - 1, apres - 1)
            } else if avant == nb {
                ancien
            } else {
                rang + proportion(ancien - rang, avant - nb, apres - nb)
            };
            (ancien, nouveau)
        })
        .collect()
}

fn proportion(valeur: i32, total: i32, cible: i32) -> i32 {
    if total <= 0 {
        return 0;
    }
    ((i64::from(valeur) * i64::from(cible) + i64::from(total / 2)) / i64::from(total)) as i32
}

struct Groupe<'a> {
    source: Rect,
    cible: Rect,
    elements: Vec<(&'a str, Position)>,
}

fn groupes<'a>(initial: &'a Bureau, actuel: &Bureau) -> Result<Vec<Groupe<'a>>, String> {
    if initial
        .grille
        .pas
        .iter()
        .chain(&actuel.grille.pas)
        .any(|p| *p <= 0)
    {
        return Err("Grille des icônes indisponible".into());
    }
    let principal = principal(actuel)?;
    let depart = origine(initial);
    let arrivee = origine(actuel);
    let mut groupes: BTreeMap<Rect, Groupe<'a>> = BTreeMap::new();
    for (id, &p) in &initial.positions {
        if !actuel.positions.contains_key(id) {
            continue;
        }
        let Some(e) = initial.ecrans.iter().find(|e| contient(zone(e, depart), p)) else {
            return Err("Position hors du bureau d’origine".into());
        };
        // En extension, la sortie de diffusion devient le bureau principal.
        // Si un écran disparaît, ses éléments rejoignent la surface principale.
        let sortie = actuel
            .ecrans
            .iter()
            .find(|s| !e.principal && !s.principal && s.id == e.id)
            .unwrap_or(principal);
        let source = zone(e, depart);
        let cible = zone(sortie, arrivee);
        let g = groupes.entry(cible).or_insert_with(|| Groupe {
            source,
            cible,
            elements: Vec::new(),
        });
        for i in 0..2 {
            g.source[i] = g.source[i].min(source[i]);
            g.source[i + 2] = g.source[i + 2].max(source[i + 2]);
        }
        g.elements.push((id, p));
    }
    if groupes.is_empty() {
        return Err("Aucune icône d’origine dans la vue".into());
    }
    Ok(groupes.into_values().collect())
}

// La largeur d'une case dépend aussi du libellé et peut rester constante.
// Estimer le gain vertical, puis toujours relire le pas réel dans le Shell.
pub(super) fn taille(initial: &Bureau, actuel: &Bureau) -> Result<i32, String> {
    let mut taille = actuel.grille.taille;
    for g in groupes(initial, actuel)? {
        let lignes = g
            .elements
            .iter()
            .map(|(_, p)| case(*p, g.source, initial.grille.pas)[1])
            .collect::<BTreeSet<_>>();
        let [nx, ny] = dimensions(g.cible, actuel.grille.pas);
        let besoin = (lignes.len() as i32).max((g.elements.len() as i32 + nx - 1) / nx);
        if besoin > ny {
            let hauteur = (g.cible[3] - g.cible[1]) / besoin;
            let dpi = actuel
                .ecrans
                .iter()
                .find(|e| zone(e, origine(actuel)) == g.cible)
                .map_or(96, |e| e.dpi[1].clamp(96, 960)) as i32;
            let reduction = ((actuel.grille.pas[1] - hauteur) * 96 + dpi - 1) / dpi;
            taille = taille.min(actuel.grille.taille - reduction);
        }
    }
    Ok(taille.max(16).min(actuel.grille.taille))
}

fn voisine(p: Position, n: Position, prises: &mut BTreeSet<Position>) -> Option<Position> {
    // Les cases exactes ont toutes été réservées avant cette recherche.
    for d in 1..n[0] + n[1] {
        for dx in -d..=d {
            let dy = d - dx.abs();
            for y in [p[1] - dy, p[1] + dy] {
                let x = p[0] + dx;
                if (0..n[0]).contains(&x) && (0..n[1]).contains(&y) && prises.insert([x, y]) {
                    return Some([x, y]);
                }
            }
        }
    }
    None
}

pub(super) fn plan<'a>(
    initial: &'a Bureau,
    actuel: &Bureau,
) -> Result<Vec<(&'a str, Position)>, String> {
    if initial.compatible(actuel) {
        initial.mouvements(actuel)?;
        return Ok(initial
            .positions
            .iter()
            .filter(|(id, _)| actuel.positions.contains_key(*id))
            .map(|(id, p)| (id.as_str(), *p))
            .collect());
    }
    let mut resultat = Vec::new();
    let pas = actuel.grille.pas;
    for g in groupes(initial, actuel)? {
        let avant = dimensions(g.source, initial.grille.pas);
        let apres = dimensions(g.cible, pas);
        let mut prises = BTreeSet::new();
        // L'Explorateur arrondit les marges selon la taille de l'icône et le DPI.
        // Lire le décalage d'une case réelle de cette sortie quand il en existe.
        let mut decalage = [((pas[0] - actuel.grille.taille) / 2).max(0), 0];
        let mut marges = BTreeMap::new();
        for (id, &p) in &actuel.positions {
            if !contient(g.cible, p) {
                continue;
            }
            if !initial.positions.contains_key(id) {
                prises.insert(case(p, g.cible, pas));
            }
            if actuel.grille.alignee {
                let d = [(p[0] - g.cible[0]) % pas[0], (p[1] - g.cible[1]) % pas[1]];
                if d[0] + actuel.grille.taille <= pas[0] && d[1] + actuel.grille.taille <= pas[1] {
                    *marges.entry(d).or_insert(0_u32) += 1;
                }
            }
        }
        if let Some((d, _)) = marges
            .into_iter()
            .max_by_key(|(d, n)| (*n, std::cmp::Reverse(d[1])))
        {
            decalage = d
        }
        if g.elements.len() + prises.len() > (apres[0] as usize) * (apres[1] as usize) {
            return Err("Espace insuffisant pour toutes les icônes".into());
        }
        let axes: [BTreeMap<i32, i32>; 2] = std::array::from_fn(|i| {
            let indices = g
                .elements
                .iter()
                .map(|(_, p)| case(*p, g.source, initial.grille.pas)[i])
                .collect();
            axe(&indices, avant[i], apres[i])
        });
        let mut elements = g.elements;
        elements.sort_unstable_by_key(|(_, p)| (p[1], p[0]));
        let mut conflits = Vec::new();
        let point = |c: Position| std::array::from_fn(|i| g.cible[i] + decalage[i] + c[i] * pas[i]);
        for (id, p) in elements {
            let c = case(p, g.source, initial.grille.pas);
            if !actuel.grille.alignee {
                // En placement libre, conserver les décalages entre les icônes
                // au lieu de ranger le bureau sur une grille que le compte a désactivée.
                let libre = std::array::from_fn(|i| {
                    let ancien = (g.source[i + 2] - g.source[i] - initial.grille.pas[i]).max(0);
                    let nouveau = (g.cible[i + 2] - g.cible[i] - pas[i]).max(0);
                    g.cible[i] + proportion((p[i] - g.source[i]).clamp(0, ancien), ancien, nouveau)
                });
                if prises.insert(case(libre, g.cible, pas)) {
                    resultat.push((id, libre));
                    continue;
                }
            }
            let cible = std::array::from_fn(|i| axes[i][&c[i]]);
            if prises.insert(cible) {
                resultat.push((id, point(cible)));
            } else {
                conflits.push((id, cible));
            }
        }
        for (id, c) in conflits {
            let voisine = voisine(c, apres, &mut prises).ok_or("Aucune case libre")?;
            resultat.push((id, point(voisine)));
        }
    }
    Ok(resultat)
}

#[cfg(test)]
pub(super) fn conforme(initial: &Bureau, actuel: &Bureau) -> Result<bool, String> {
    Ok(plan(initial, actuel)?
        .iter()
        .all(|(id, p)| actuel.positions.get(*id) == Some(p)))
}
