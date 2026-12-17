#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn lancer() -> Result<(), String> {
    use accio_pc_interface::contrat::ModeInstallation;
    let a: Vec<_> = std::env::args().skip(1).collect();
    match a.as_slice() {
        [op, mode, taille, politique, suite @ ..]
            if op == "--assistant" && (suite.is_empty() || suite.len() == 2) =>
        {
            let plus_recent = mode == "recente";
            let mode = match mode.as_str() {
                "installation" => ModeInstallation::Installation,
                "retrait" => ModeInstallation::Desinstallation,
                "reparation" | "recente" => ModeInstallation::Reparation,
                "maj" => ModeInstallation::MiseAJour,
                _ => return Err("Parcours inconnu.".into()),
            };
            accio_pc_interface::assistant::ouvrir(
                mode,
                taille.parse().map_err(|_| "Taille invalide.")?,
                politique == "oui",
                accio_pc::materiel::version_windows()?.est_windows_11(),
                plus_recent,
            )
        }
        [op, n, pid, mode]
            if op == "--synchroniser" && matches!(mode.as_str(), "icone" | "fenetre") =>
        {
            let n = n.parse().map_err(|_| "Séquence invalide.")?;
            let pid = pid.parse().map_err(|_| "Processus invalide.")?;
            if let Err(e) = accio_pc_interface::synchronisation::terminer(n, pid, mode == "icone") {
                eprintln!("{e}");
                return accio_pc_interface::bureau::ouvrir_apres_erreur();
            }
            Ok(())
        }
        [] => accio_pc_interface::bureau::ouvrir(false, false),
        [op] if op == "--notification" => accio_pc_interface::bureau::ouvrir(false, true),
        [op] if op == "--associer" => accio_pc_interface::bureau::ouvrir(true, false),
        _ => Err("Commande inconnue.".into()),
    }
}
#[cfg(windows)]
fn main() -> std::process::ExitCode {
    accio_pc_interface::rapports::surveiller_arret();
    if let Err(e) = lancer() {
        eprintln!("{e}");
        accio_pc_interface::rapports::echec_demarrage();
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Le connecteur du service Windows est indisponible sur cette plateforme.");
}
