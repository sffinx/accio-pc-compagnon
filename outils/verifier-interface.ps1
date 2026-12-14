# Contrôle les textes et ressources de l’interface, sans interdire les imports du langage.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$depot = Split-Path $PSScriptRoot -Parent
$ui = Join-Path $depot 'interface'
$chemins = @(
    Get-ChildItem (Join-Path $ui 'ui') -Filter '*.slint' -Recurse -File
    Get-ChildItem (Join-Path $ui 'src') -Filter '*.rs' -Recurse -File
    Get-ChildItem (Join-Path $depot 'outils/alpha') -Filter '*.cs' -File
    # Le bureau affiche ce texte. Les autres notices du paquet restent dans licences/.
    Get-Item (Join-Path $depot 'LICENSE')
)
foreach ($f in $chemins) {
    $ligne = 0
    foreach ($texte in [IO.File]::ReadAllLines($f.FullName)) {
        $ligne++
        if ($texte.TrimStart().StartsWith('//')) { continue }
        if ($f.Extension -eq '.slint' -and $texte -match '^\s*(import|export)\s+.*\s+from\s+"[^"]+\.slint";\s*$') { continue }
        if (($f.Name -eq 'LICENSE' -and $texte -match 'slint') -or $texte -match '"[^"]*slint[^"]*"') {
            throw "Crédit ou ressource inattendu dans $($f.Name), ligne $ligne."
        }
    }
}
foreach ($f in Get-ChildItem (Join-Path $ui 'ressources') -File -Recurse) {
    if ($f.Name -match 'slint') { throw "Ressource inattendue dans $($f.Name)." }
}
"Interface contrôlée, $($chemins.Count) fichiers de texte."
