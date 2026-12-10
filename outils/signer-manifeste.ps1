#Requires -Version 7.6
# Signe manifeste.json d'un paquet (signature hybride Ed25519 + ML-DSA-87), puis le vérifie.
# Les clés privées sont déchiffrées en mémoire et passent à l'outil par l'entrée standard :
# rien n'est écrit en clair sur le disque, rien n'est affiché.
param(
    [Parameter(Mandatory)][string]$Paquet,
    [string]$Coffre = (Join-Path $env:LOCALAPPDATA 'AccioPC-dev\signature-mises-a-jour'),
    [string]$Outil = (Join-Path $PSScriptRoot '..\target\release\accio-publication.exe')
)
$ErrorActionPreference = 'Stop'

$Paquet = (Resolve-Path -LiteralPath $Paquet).Path
if (-not (Test-Path -LiteralPath (Join-Path $Paquet 'manifeste.json'))) { throw "manifeste.json absent de $Paquet." }
if (-not (Test-Path -LiteralPath $Outil)) { throw "Outil de publication absent : $Outil (cargo build --release -p accio-pc-securite --bin accio-publication --features outil-publication)." }

$entropieEd = [Text.Encoding]::UTF8.GetBytes('Accio PC - cle de publication Ed25519')
$entropieMl = [Text.Encoding]::UTF8.GetBytes('Accio PC - cle de publication ML-DSA-87')
$portee = [Security.Cryptography.DataProtectionScope]::CurrentUser

function Read-CleProtegee([string]$fichier, [byte[]]$entropie) {
    [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($fichier), $entropie, $portee)
}

$edHex = $null; $mlHex = $null; $octets = $null
try {
    # Ed25519 : chiffrée par DPAPI si elle l'est déjà, sinon le PEM d'origine (PKCS#8).
    $edDpapi = Join-Path $Coffre 'signature-ed25519.dpapi'
    $edPem = Join-Path $Coffre 'signature-ed25519.pem'
    if (Test-Path -LiteralPath $edDpapi) {
        $octets = Read-CleProtegee $edDpapi $entropieEd
        $edHex = [Text.Encoding]::ASCII.GetString($octets)
    } elseif (Test-Path -LiteralPath $edPem) {
        $pem = [IO.File]::ReadAllText($edPem)
        if ($pem -notmatch '-----BEGIN PRIVATE KEY-----\s*([A-Za-z0-9+/=\s]+?)\s*-----END PRIVATE KEY-----') { throw 'signature-ed25519.pem : bloc PRIVATE KEY introuvable.' }
        $octets = [Convert]::FromBase64String(($Matches[1] -replace '\s', ''))
        $Matches.Clear(); $pem = $null
        $edHex = [Convert]::ToHexString($octets).ToLowerInvariant()
    } else {
        throw "Clé Ed25519 absente de $Coffre."
    }
    [Array]::Clear($octets)

    $octets = Read-CleProtegee (Join-Path $Coffre 'signature-mldsa87.dpapi') $entropieMl
    $mlHex = [Text.Encoding]::ASCII.GetString($octets)
    [Array]::Clear($octets)

    foreach ($h in $edHex, $mlHex) {
        if ($h -cnotmatch '\A[0-9a-f]+\z') { throw 'Clé déchiffrée au format inattendu.' }
    }

    $info = [Diagnostics.ProcessStartInfo]::new($Outil)
    $info.ArgumentList.Add('signer'); $info.ArgumentList.Add($Paquet)
    $info.RedirectStandardInput = $true
    $info.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($info)
    $p.StandardInput.Write("$edHex`n$mlHex`n")
    $p.StandardInput.Close()
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { throw "Signature refusée ($($p.ExitCode))." }
} finally {
    $edHex = $null; $mlHex = $null
    if ($octets) { [Array]::Clear($octets) }
    [GC]::Collect()
}

& $Outil verifier $Paquet
if ($LASTEXITCODE -ne 0) { throw "Vérification échouée ($LASTEXITCODE)." }
