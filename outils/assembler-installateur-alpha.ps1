#Requires -Version 7.6
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Paquet,
    [Parameter(Mandatory)][string]$Verificateur,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$racine = (Get-Item -LiteralPath $Paquet).FullName
$sortie = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $sortie) { throw 'La destination existe déjà.' }
& (Get-Item -LiteralPath $Verificateur).FullName verifier-paquet $racine
if ($LASTEXITCODE) { throw 'Le paquet doit être authentifié avant compilation.' }
$m = Get-Content -LiteralPath (Join-Path $racine 'manifeste.json') -Raw | ConvertFrom-Json
$certificat = @($m.fichiers | Where-Object chemin -CEQ 'pilotes/ecran/AccioVDD.cer')
$compagnon = @($m.fichiers | Where-Object chemin -CEQ 'accio-pc.exe')
if ($certificat.Count -ne 1 -or $compagnon.Count -ne 1 -or $m.editeurs.ecran -notcontains $certificat[0].sha256) {
    throw 'Certificat alpha et compagnon authentifiés requis.'
}
$temp = [IO.Directory]::CreateTempSubdirectory('accio-assemblage-')
$zip = Join-Path $temp.FullName 'paquet.zip'
$parametres = Join-Path $temp.FullName 'Parametres.cs'
$exe = Join-Path $temp.FullName 'Installateur.exe'
try {
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($nom in (@($m.fichiers.chemin) + @('manifeste.json', 'manifeste.sig'))) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $racine $nom), $nom) | Out-Null
        }
    } finally { $archive.Dispose() }
    $code = 'internal static class Parametres { public const string Certificat = "' + $certificat[0].sha256.ToUpperInvariant() +
        '"; public const string Compagnon = "' + $compagnon[0].sha256.ToUpperInvariant() + '"; }'
    [IO.File]::WriteAllText($parametres, $code)
    $csc = Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    $info = [Diagnostics.ProcessStartInfo]::new($csc)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $arguments = @('/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/utf8output', '/codepage:65001',
        '/reference:System.Windows.Forms.dll', '/reference:System.Drawing.dll', '/reference:System.IO.Compression.dll',
        ('/win32manifest:' + (Join-Path $PSScriptRoot 'alpha/installation.manifest')),
        ('/win32icon:' + (Join-Path $PSScriptRoot '../ressources/accio-pc.ico')), ('/out:' + $exe),
        ('/resource:' + $zip + ',Paquet'), $parametres, (Join-Path $PSScriptRoot 'alpha/Installateur.cs'))
    foreach ($argu in $arguments) { $info.ArgumentList.Add($argu) }
    $proc = [Diagnostics.Process]::Start($info)
    try { $proc.WaitForExit(); if ($proc.ExitCode) { throw "Compilation de l’installateur en échec." } }
    finally { $proc.Dispose() }
    [IO.File]::Copy($exe, $sortie, $false)
    Get-FileHash -LiteralPath $sortie
} finally {
    foreach ($fichier in $zip, $parametres, $exe) {
        if ([IO.File]::Exists($fichier)) { [IO.File]::Delete($fichier) }
    }
    [IO.Directory]::Delete($temp.FullName, $false)
}
