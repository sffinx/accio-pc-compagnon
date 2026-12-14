#Requires -Version 7.6
# Exercice en VM avant le renouvellement. Ne traite que les deux signatures existantes.
# Aucune clé requise. Aucun ajout de confiance. Jamais d’écriture dans le paquet original.
[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)][string]$Paquet,
    [Parameter(Mandatory)][string]$Verificateur,
    [Parameter(Mandatory)][string]$SignTool,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
if ((Get-CimInstance Win32_ComputerSystem).Model -ne 'Virtual Machine') {
    throw 'Cet essai est réservé à la machine virtuelle Hyper-V.'
}
$outil = (Get-Item -LiteralPath $SignTool).FullName
$sdk = Get-AuthenticodeSignature -LiteralPath $outil
if ($sdk.Status -ne 'Valid' -or $sdk.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)' -or
    [IO.Path]::GetFileName($outil) -ine 'signtool.exe') { throw 'SignTool Microsoft non reconnu.' }
$source = (Get-Item -LiteralPath $Paquet).FullName
& (Get-Item -LiteralPath $Verificateur).FullName verifier-paquet $source
if ($LASTEXITCODE) { throw 'Le paquet source doit être authentifié.' }
$sortie = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if ((Test-Path -LiteralPath $sortie) -or $sortie.StartsWith($source + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Une destination neuve et extérieure au paquet est requise.'
}
$entrees = (Get-Content -LiteralPath (Join-Path $source 'manifeste.json') -Raw | ConvertFrom-Json).fichiers
$dossier = Join-Path $source 'pilotes\ecran'
$editeur = (Get-FileHash -LiteralPath (Join-Path $dossier 'AccioVDD.cer')).Hash
$noms = 'AccioVDD.dll','AccioVDD.cat','AccioVDD.cer','AccioVDD.inf'
foreach ($nom in $noms) {
    $entree = @($entrees | Where-Object chemin -CEQ "pilotes/ecran/$nom")
    $fichier = Get-Item -LiteralPath (Join-Path $dossier $nom)
    if ($entree.Count -ne 1 -or $fichier.Attributes -band [IO.FileAttributes]::ReparsePoint -or
        (Get-FileHash -LiteralPath $fichier.FullName).Hash -ne $entree[0].sha256) {
        throw "Source différente du manifeste pour $nom."
    }
    if ($fichier.Extension -in '.dll','.cat') {
        $signature = Get-AuthenticodeSignature -LiteralPath $fichier.FullName
        if (!$signature.SignerCertificate -or $signature.SignerCertificate.GetCertHashString('SHA256') -ne $editeur -or
            $signature.TimeStamperCertificate -or $signature.SignerCertificate.NotAfter -le (Get-Date)) {
            throw "Une signature primaire en cours de validité et sans horodatage est requise pour $nom."
        }
    }
}

$autorite = 'http://timestamp.digicert.com'
if (!$PSCmdlet.ShouldProcess($sortie, "Horodater les copies via $autorite")) { return }
$parent = (Get-Item -LiteralPath ([IO.Path]::GetDirectoryName($sortie))).FullName
$travail = Join-Path $parent ('.accio-essai-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $travail)
try {
    foreach ($nom in $noms) {
        [IO.File]::Copy((Join-Path $dossier $nom), (Join-Path $travail $nom), $false)
    }
    $preuves = foreach ($nom in 'AccioVDD.dll','AccioVDD.cat') {
        $cible = Join-Path $travail $nom
        $info = [Diagnostics.ProcessStartInfo]::new($outil)
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        foreach ($argu in 'timestamp','/tr',$autorite,'/td','SHA256',$cible) { $info.ArgumentList.Add($argu) }
        $p = [Diagnostics.Process]::Start($info)
        try {
            if (!$p.WaitForExit(90000)) {
                $p.Kill()
                $p.WaitForExit()
                throw "Délai d’horodatage dépassé pour $nom."
            }
            if ($p.ExitCode -ne 0) { throw "Échec de l’horodatage de $nom, code $($p.ExitCode)." }
        } finally { $p.Dispose() }
        & (Join-Path $PSScriptRoot 'verifier-horodatage.ps1') -Fichier $cible -Editeur $editeur
    }
    [IO.Directory]::Move($travail, $sortie)
    $preuves
} finally {
    if ([IO.Directory]::Exists($travail)) {
        foreach ($nom in $noms) { [IO.File]::Delete((Join-Path $travail $nom)) }
        [IO.Directory]::Delete($travail, $false)
    }
}
