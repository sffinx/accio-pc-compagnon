# Vérifie qu'aucun fichier livré ne contient les noms « Sunshine » ni « Moonlight » : ni dans son
# nom, ni dans son contenu (texte ASCII ou UTF-8, et UTF-16 comme les ressources de Windows).
# Exigence : ces noms n'apparaissent nulle part dans le produit, même cachés ; seulement dans
# les textes de licence et « À propos ». Lancé par la compilation GitHub et par
# outils/construire-moteur.ps1.
#
#   pwsh -File outils/verifier-noms.ps1 -Chemins <fichier ou dossier>... [-Autres <motif>...]
#
# -Autres : motifs interdits en plus (expressions régulières), par exemple les chemins de la
# machine de compilation. Échoue au premier fichier fautif, en nommant ce qu'il contient.

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]] $Chemins,
    [string[]] $Autres = @()
)

$ErrorActionPreference = 'Stop'
$motif = [regex]::new((@('sunshine', 'moonlight') + $Autres) -join '|', 'IgnoreCase')
$fichiers = @(foreach ($c in $Chemins) {
        if (-not (Test-Path $c)) { throw "Absent : $c" }
        Get-ChildItem $c -Recurse -File
    })
foreach ($f in $fichiers) {
    if ($motif.IsMatch($f.Name)) { throw "Nom de fichier interdit : $($f.FullName)" }
    $octets = [IO.File]::ReadAllBytes($f.FullName)
    # UTF-16 lu aux deux alignements : une chaîne peut commencer à une adresse impaire
    $textes = @([Text.Encoding]::Latin1.GetString($octets), [Text.Encoding]::Unicode.GetString($octets))
    if ($octets.Length -gt 1) { $textes += [Text.Encoding]::Unicode.GetString($octets, 1, $octets.Length - 1) }
    foreach ($texte in $textes) {
        $trouves = @($motif.Matches($texte) | ForEach-Object Value | Sort-Object -Unique)
        if ($trouves) { throw "$($f.FullName) contient : $($trouves -join ', ')" }
    }
}
Write-Output "Aucun nom interdit dans $($fichiers.Count) fichiers"
