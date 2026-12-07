//! Mesures du processus de test isolé, sans droits d’administration.
use serde_json::Value;
use std::os::windows::process::CommandExt;

pub(crate) fn mesurer(etape: &str, port: u16) -> Value {
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("outils/mesurer-endurance.ps1");
    let r = std::process::Command::new("pwsh.exe")
        .args(["-NoProfile", "-File"])
        .arg(script)
        .arg("-Processus")
        .arg(std::process::id().to_string())
        .arg("-Port")
        .arg(port.to_string())
        .creation_flags(0x0800_0000)
        .output()
        .expect("mesure Windows");
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let mesure: Value = serde_json::from_slice(&r.stdout).expect("mesure JSON");
    println!("{etape} {mesure}");
    mesure
}

pub(crate) fn verifier(avant: &Value, apres: &Value) {
    for cle in ["ecoutes", "etablies"] {
        assert_eq!(avant[cle], apres[cle], "{cle}");
    }
    let n = |v: &Value, cle: &str| v[cle].as_i64().expect("nombre");
    assert!(
        n(apres, "handles") <= n(avant, "handles") + 2,
        "handles non libérés"
    );
    // Les allocateurs gardent des pages après la fermeture d’une connexion.
    assert!(
        n(apres, "prive") <= n(avant, "prive") + 2 * 1024 * 1024,
        "croissance privée supérieure à 2 Mio"
    );
}
