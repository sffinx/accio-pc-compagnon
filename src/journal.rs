//! Deux générations par journal, sous un verrou commun aux processus qui y écrivent.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const TAILLE: usize = 2_500_000;

pub fn ecrire(chemin: &Path, contenu: &[u8]) -> io::Result<()> {
    ecrire_limite(chemin, contenu, TAILLE)
}

fn ecrire_limite(chemin: &Path, contenu: &[u8], limite: usize) -> io::Result<()> {
    let garde = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(chemin.with_added_extension("lock"))?;
    garde.lock()?;
    for bloc in contenu.chunks(limite) {
        let f = OpenOptions::new().create(true).append(true).open(chemin)?;
        let taille = f.metadata()?.len();
        if taille + bloc.len() as u64 <= limite as u64 {
            let mut f = f;
            f.write_all(bloc)?;
        } else {
            drop(f);
            let ancien = chemin.with_added_extension("1");
            std::fs::rename(chemin, &ancien)?;
            // Une mise à jour peut rencontrer un ancien journal sans limite.
            if taille > limite as u64 {
                File::options()
                    .write(true)
                    .open(ancien)?
                    .set_len(limite as u64)?;
            }
            File::create(chemin)?.write_all(bloc)?;
        }
    }
    Ok(())
}

pub fn sortie(chemin: PathBuf) -> io::Result<std::io::PipeWriter> {
    let (lecture, ecriture) = io::pipe()?;
    std::thread::Builder::new()
        .name("journal du processus".into())
        .spawn(move || {
            let mut entree = lecture;
            let mut bloc = [0; 8192];
            while let Ok(n) = entree.read(&mut bloc) {
                if n == 0 {
                    break;
                }
                let _ = ecrire(&chemin, &bloc[..n]);
            }
        })?;
    Ok(ecriture)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deux_generations_bornees() {
        let p = std::env::temp_dir().join(format!("accio-journal-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        for c in [b"11111", b"22222", b"33333"] {
            ecrire_limite(&p, c, 5).unwrap();
        }
        assert_eq!(std::fs::read(&p).unwrap(), b"33333");
        assert_eq!(
            std::fs::read(p.with_added_extension("1")).unwrap(),
            b"22222"
        );
        for nom in [
            p.clone(),
            p.with_added_extension("1"),
            p.with_added_extension("lock"),
        ] {
            std::fs::remove_file(nom).unwrap();
        }
    }
}
