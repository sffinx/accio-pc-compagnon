#Requires -Version 7.6
# Migration unique de la clé de publication existante, pour le même compte Windows.
# Le témoin doit déjà être signé et vérifiable. Aucun nouveau manifeste n'est publié.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Temoin,
    [string]$Coffre = (Join-Path $env:LOCALAPPDATA 'AccioPC-dev\signature-mises-a-jour'),
    [string]$Outil = (Join-Path $PSScriptRoot '..\target\release\accio-publication.exe')
)
$ErrorActionPreference = 'Stop'
$source = Join-Path $Coffre 'signature-ed25519.pem'
$cible = Join-Path $Coffre 'signature-ed25519.dpapi'
$entropie = [Text.Encoding]::UTF8.GetBytes('Accio PC - cle de publication Ed25519')
$portee = [Security.Cryptography.DataProtectionScope]::CurrentUser
$travail = Join-Path $Coffre ('verification-' + [guid]::NewGuid().ToString('N'))
foreach ($fichier in $Coffre, $source, $Outil, $Temoin) {
    $info = Get-Item -LiteralPath $fichier
    if ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Chemin indirect refusé.' }
}
if ((Get-Item -LiteralPath $source).Length -gt 4096) { throw 'Clé Ed25519 invalide.' }
& $Outil verifier $Temoin
if ($LASTEXITCODE) { throw 'Le manifeste de référence doit être signé avec les deux clés de publication.' }
$der = $brut = $relu = $null
try {
    $texte = [IO.File]::ReadAllText($source)
    if ($texte -cnotmatch '\A\s*-----BEGIN PRIVATE KEY-----\s*([A-Za-z0-9+/=\s]+?)\s*-----END PRIVATE KEY-----\s*\z') {
        throw 'Clé PKCS#8 attendue.'
    }
    $der = [Convert]::FromBase64String($Matches[1])
    $Matches.Clear()
    $texte = $null
    $brut = [Text.Encoding]::ASCII.GetBytes([Convert]::ToHexStringLower($der))
    if (!(Test-Path -LiteralPath $cible)) {
        $protege = [Security.Cryptography.ProtectedData]::Protect($brut, $entropie, $portee)
        $flux = [IO.File]::Open($cible, 'CreateNew', 'Write', 'None')
        try { $flux.Write($protege); $flux.Flush($true) } finally { $flux.Dispose() }
    }
    $info = Get-Item -LiteralPath $cible
    if (($info.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $info.Length -gt 16384) {
        throw 'Fichier DPAPI non reconnu.'
    }
    $relu = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($cible), $entropie, $portee)
    if (![Security.Cryptography.CryptographicOperations]::FixedTimeEquals($brut, $relu)) {
        throw 'Les clés diffèrent. Copie précédente conservée.'
    }
    New-Item -Path $travail -ItemType Directory | Out-Null
    Copy-Item -LiteralPath (Join-Path $Temoin 'manifeste.json') -Destination $travail
    & (Join-Path $PSScriptRoot 'signer-manifeste.ps1') -Paquet $travail -Coffre $Coffre -Outil $Outil
    if ($LASTEXITCODE -ne 0) { throw 'Contrôle cryptographique en échec.' }
    if ([IO.File]::ReadAllText($source) -cnotmatch '\A\s*-----BEGIN PRIVATE KEY-----\s*([A-Za-z0-9+/=\s]+?)\s*-----END PRIVATE KEY-----\s*\z' -or
        ![Security.Cryptography.CryptographicOperations]::FixedTimeEquals($der, [Convert]::FromBase64String($Matches[1]))) {
        throw 'La clé a changé pendant la vérification.'
    }
    $Matches.Clear()
    Remove-Item -LiteralPath $source
    'Clé Ed25519 chiffrée, relue et vérifiée avec la clé publique du compagnon.'
} finally {
    foreach ($tableau in $brut, $relu, $der) { if ($tableau) { [Array]::Clear($tableau) } }
    $texte = $null
    if (Test-Path -LiteralPath $travail) {
        foreach ($nom in 'manifeste.json', 'manifeste.sig') {
            $fichier = Join-Path $travail $nom
            if (Test-Path -LiteralPath $fichier) { Remove-Item -LiteralPath $fichier }
        }
        [IO.Directory]::Delete($travail)
    }
}
