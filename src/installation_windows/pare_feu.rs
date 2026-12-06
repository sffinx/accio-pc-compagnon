//! Règles possédées par l'installation, sans retrait global du groupe.
pub struct PareFeu {
    pub regles: Vec<crate::pare_feu::Regle>,
}
impl crate::installation::Composant for PareFeu {
    fn nom(&self) -> &'static str {
        "pare-feu"
    }
    fn present(&self) -> Result<bool, String> {
        crate::pare_feu::presentes_precises(&self.regles)
    }
    fn installer(&mut self) -> Result<(), String> {
        crate::pare_feu::installer_precises(&self.regles)
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        crate::pare_feu::retirer_precises(&self.regles)
    }
}
