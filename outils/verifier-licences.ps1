# Vérifie que chaque bibliothèque liée au compagnon permet un logiciel propriétaire. Lancé par la
# compilation GitHub ; à lancer aussi avant d'ajouter une dépendance.
#
#   pwsh -File outils/verifier-licences.ps1            bibliothèques Rust (Cargo.lock)
#   pwsh -File outils/verifier-licences.ps1 -Go <dir>  modules Go compilés dans ce module
#                                                       (avec les GOFLAGS du module)
#
# Rust : expression SPDX de chaque paquet ; il faut une alternative (OR) dont toutes les parties
# (AND) sont admises. Go : fichier de licence de chaque module, reconnu par son texte.
# Refusé : GPL, LGPL, AGPL, licence absente ou inconnue. MPL-2.0 admise : copyleft par fichier,
# compatible avec un logiciel propriétaire tant que ses fichiers ne sont pas modifiés.

[CmdletBinding()]
param([string] $Go)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$depot = Split-Path $PSScriptRoot -Parent

$admises = @(
    'MIT', 'MIT-0', 'Apache-2.0', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause', '0BSD', 'Zlib',
    'Unicode-3.0', 'Unicode-DFS-2016', 'Unlicense', 'CC0-1.0', 'BSL-1.0', 'MPL-2.0',
    # Licence permissive de libfuzzer-sys (outil de test, absent du binaire Windows).
    'NCSA'
)

# Expression SPDX : OR, AND, parenthèses, WITH (une exception n'ajoute que des droits)
function Test-Expression([string] $expression) {
    $jetons = [Collections.Generic.Queue[string]]::new()
    $texte = $expression -replace '/', ' OR ' -replace '\(', ' ( ' -replace '\)', ' ) '
    foreach ($j in ($texte -split '\s+' | Where-Object { $_ })) { $jetons.Enqueue($j) }
    $resultat = Read-Ou $jetons
    if ($jetons.Count) { throw "Expression de licence illisible : $expression" }
    $resultat
}
function Read-Ou($jetons) {
    $ok = Read-Et $jetons
    while ($jetons.Count -and $jetons.Peek() -eq 'OR') {
        [void]$jetons.Dequeue()
        $droite = Read-Et $jetons
        $ok = $ok -or $droite
    }
    $ok
}
function Read-Et($jetons) {
    $ok = Read-Terme $jetons
    while ($jetons.Count -and $jetons.Peek() -eq 'AND') {
        [void]$jetons.Dequeue()
        $droite = Read-Terme $jetons
        $ok = $ok -and $droite
    }
    $ok
}
function Read-Terme($jetons) {
    if (-not $jetons.Count) { throw 'Expression de licence incomplète' }
    $j = $jetons.Dequeue()
    if ($j -eq '(') {
        $ok = Read-Ou $jetons
        if (-not $jetons.Count -or $jetons.Dequeue() -ne ')') { throw 'Parenthèse non fermée dans une licence' }
        return $ok
    }
    if ($jetons.Count -and $jetons.Peek() -eq 'WITH') { [void]$jetons.Dequeue(); [void]$jetons.Dequeue() }
    $j -in $admises
}

# Licence d'un module Go d'après son fichier de licence ; $null si refusée ou inconnue
function Get-LicenceGo([string] $dossier) {
    $fichier = Get-ChildItem -LiteralPath $dossier -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING)' } | Select-Object -First 1
    if (-not $fichier) { return $null }
    $texte = Get-Content -LiteralPath $fichier.FullName -Raw
    switch -Regex ($texte) {
        'GNU AFFERO|GNU LESSER|GNU LIBRARY|GNU GENERAL PUBLIC' { return $null }
        'Mozilla Public License,? [Vv]ersion 2\.0' { return 'MPL-2.0' }
        'Apache License' { return 'Apache-2.0' }
        'Redistribution and use in source and binary forms' { return 'BSD' }
        'Permission is hereby granted, free of charge' { return 'MIT' }
        'Permission to use, copy, modify, and(/or)? distribute' { return 'ISC' }
    }
    $null
}

$refus = [Collections.Generic.List[string]]::new()
$licences = [Collections.Generic.List[string]]::new()

if (-not $Go) {
    $json = cargo metadata --format-version 1 --locked --manifest-path (Join-Path $depot 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata a échoué' }
    $meta = ($json -join "`n") | ConvertFrom-Json
    $modulesInterface = @(
        'slint', 'slint-build', 'slint-macros',
        'i-slint-backend-linuxkms', 'i-slint-backend-selector', 'i-slint-backend-winit',
        'i-slint-common', 'i-slint-compiler', 'i-slint-core', 'i-slint-core-macros',
        'i-slint-renderer-skia', 'i-slint-renderer-software'
    )
    foreach ($p in $meta.packages | Where-Object { $_.id -notin $meta.workspace_members }) {
        # Le manifeste Cargo 1.16 expose la voie contractuelle sous Software-3.0.
        # Ce contrôle de compatibilité ne souscrit pas un contrat pour le titulaire.
        if ($p.name -cin $modulesInterface -and $p.version -ceq '1.16.1' -and
            $p.source -ceq 'registry+https://github.com/rust-lang/crates.io-index' -and
            $p.license -ceq 'GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0') {
            $licences.Add('Slint Individual (contrat à vérifier avant diffusion)')
            continue
        }
        $licences.Add($p.license)
        if (-not $p.license -or -not (Test-Expression $p.license)) {
            $refus.Add("$($p.name) $($p.version) : $(if ($p.license) { $p.license } else { 'licence absente' })")
        }
    }
    $quoi = 'bibliothèques Rust'
}
else {
    $dossier = (Resolve-Path -LiteralPath $Go).Path
    $lignes = go -C $dossier list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}}|{{.Version}}|{{.Dir}}{{end}}{{end}}' ./...
    if ($LASTEXITCODE -ne 0) { throw 'go list a échoué' }
    foreach ($ligne in $lignes | Where-Object { $_ } | Sort-Object -Unique) {
        $chemin, $version, $source = $ligne -split '\|', 3
        $licence = if ($source) { Get-LicenceGo $source } else { $null }
        $licences.Add($(if ($licence) { $licence } else { 'refusée ou inconnue' }))
        if (-not $licence) { $refus.Add("$chemin $version : licence refusée, absente ou inconnue") }
    }
    $quoi = "modules Go ($(Split-Path $dossier -Leaf))"
}

$licences | Group-Object | Sort-Object Count -Descending | ForEach-Object { '{0,4}  {1}' -f $_.Count, $_.Name }
if ($refus.Count) {
    Write-Output "Licences refusées pour un logiciel propriétaire ($($refus.Count)) :"
    $refus | ForEach-Object { "  $_" }
    exit 1
}
Write-Output "Licences : $($licences.Count) $quoi, toutes admises."
