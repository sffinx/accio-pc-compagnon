#Requires -Version 7.6
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Paquet,
    [Parameter(Mandatory)][string]$Verificateur,
    [Parameter(Mandatory)][string]$Destination,
    [switch]$AvecPage
)
$ErrorActionPreference = 'Stop'
$racine = (Get-Item -LiteralPath $Paquet).FullName
$sortie = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $sortie) { throw 'La destination existe déjà.' }
if ($AvecPage) {
    $page = [IO.Path]::ChangeExtension($sortie, '.html')
    if ([IO.Path]::GetExtension($sortie) -ine '.exe' -or (Test-Path -LiteralPath $page)) {
        throw 'Choisissez un nouveau nom de fichier .exe dont la page .html est aussi disponible.'
    }
    $modele = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'alpha/premiere-connexion.html') -Raw
}
& (Get-Item -LiteralPath $Verificateur).FullName verifier-paquet $racine
if ($LASTEXITCODE) { throw 'Le paquet doit être authentifié avant compilation.' }
$m = Get-Content -LiteralPath (Join-Path $racine 'manifeste.json') -Raw | ConvertFrom-Json
$bureau = @($m.fichiers | Where-Object chemin -CEQ 'accio-pc-bureau.exe')
if ($bureau.Count -ne 1 -or $bureau[0].sha256 -notmatch '^[A-Fa-f0-9]{64}$') {
    throw 'Une interface doit être présente dans le manifeste signé.'
}
$taille = [long](($m.fichiers | Measure-Object -Property taille -Sum).Sum)
$certificat = @($m.fichiers | Where-Object chemin -CEQ 'pilotes/ecran/AccioVDD.cer')
$compagnon = @($m.fichiers | Where-Object chemin -CEQ 'accio-pc.exe')
if ($certificat.Count -ne 1 -or $compagnon.Count -ne 1 -or $m.editeurs.ecran -notcontains $certificat[0].sha256) {
    throw 'Certificat alpha et compagnon authentifiés requis.'
}
# Une signature sans date vérifiable empêcherait les réinstallations après expiration.
foreach ($nom in 'AccioVDD.dll','AccioVDD.cat') {
    $chemin = "pilotes/ecran/$nom"
    if (@($m.fichiers | Where-Object chemin -CEQ $chemin).Count -ne 1) {
        throw "Composant du pilote absent du manifeste signé. $nom"
    }
    $null = & (Join-Path $PSScriptRoot 'alpha/verifier-horodatage.ps1') -Fichier (Join-Path $racine $chemin) -Editeur $certificat[0].sha256
}
$temp = [IO.Directory]::CreateTempSubdirectory('accio-assemblage-')
$zip = Join-Path $temp.FullName 'paquet.zip'
$parametres = Join-Path $temp.FullName 'Parametres.cs'
$exe = Join-Path $temp.FullName 'Installateur.exe'
try {
    $rsa = [Security.Cryptography.RSA]::Create(3072)
    $req = [Security.Cryptography.X509Certificates.CertificateRequest]::new(
        'CN=Sffinx', $rsa, [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    $usages = [Security.Cryptography.OidCollection]::new()
    $null = $usages.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3'))
    $req.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($usages,$true))
    $req.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($false,$false,0,$true))
    $cert = $req.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-5),[DateTimeOffset]::UtcNow.AddYears(2))
    $cer = Join-Path $temp.FullName 'assemblage.cer'
    [IO.File]::WriteAllBytes($cer,$cert.RawData)
    $csc = Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    $fin = Join-Path $temp.FullName 'FinRetrait.exe'
    $compilation = [Diagnostics.ProcessStartInfo]::new($csc)
    $compilation.UseShellExecute = $false
    $compilation.CreateNoWindow = $true
    foreach ($argu in '/nologo','/target:winexe','/platform:x64','/optimize+','/utf8output','/codepage:65001',
        '/reference:System.Windows.Forms.dll',('/out:' + $fin),('/win32manifest:' + (Join-Path $PSScriptRoot 'alpha/installation.manifest')),
        (Join-Path $PSScriptRoot 'alpha/FinRetrait.cs')) {
        $compilation.ArgumentList.Add($argu)
    }
    $proc = [Diagnostics.Process]::Start($compilation)
    try { $proc.WaitForExit(); if ($proc.ExitCode) { throw 'Échec de compilation du composant de retrait.' } }
    finally { $proc.Dispose() }
    $binaires = @($m.fichiers.chemin | Where-Object { [IO.Path]::GetExtension($_) -in '.exe','.dll','.sys','.msi' } | ForEach-Object { Join-Path $racine $_ })
    $binaires += $fin
    $version = [version]::new($m.version[0],$m.version[1],$m.version[2],0)
    & (Join-Path $PSScriptRoot 'alpha/construire-politique.ps1') -Binaires $binaires -Certificat $cer -Dossier $temp.FullName -Version $version
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($nom in (@($m.fichiers.chemin) + @('manifeste.json', 'manifeste.sig'))) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $racine $nom), $nom) | Out-Null
        }
    } finally { $archive.Dispose() }
    $code = 'internal static class Parametres { public const string Certificat = "' + $certificat[0].sha256.ToUpperInvariant() +
        '"; public const string Compagnon = "' + $compagnon[0].sha256.ToUpperInvariant() +
        '"; public const string Interface = "' + $bureau[0].sha256.ToUpperInvariant() +
        '"; public const string FinRetrait = "' + (Get-FileHash -LiteralPath $fin).Hash +
        '"; public const string Version = "' + ($m.version -join '.') +
        '"; public const long Taille = ' + $taille.ToString([Globalization.CultureInfo]::InvariantCulture) + 'L; }'
    [IO.File]::WriteAllText($parametres, $code)
    $info = [Diagnostics.ProcessStartInfo]::new($csc)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $arguments = @('/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/utf8output', '/codepage:65001',
        '/reference:System.Web.Extensions.dll', '/reference:System.Windows.Forms.dll', '/reference:System.Drawing.dll', '/reference:System.IO.Compression.dll',
        ('/win32manifest:' + (Join-Path $PSScriptRoot 'alpha/installation.manifest')),
        ('/win32icon:' + (Join-Path $PSScriptRoot '../ressources/accio-pc.ico')), ('/out:' + $exe),
        ('/resource:' + $fin + ',FinRetrait'),
        ('/resource:' + (Join-Path $temp.FullName 'Accio.cip') + ',Politique'), (Join-Path $PSScriptRoot 'alpha/Politique.cs'), ('/resource:' + $zip + ',Paquet'), $parametres, (Join-Path $PSScriptRoot 'alpha/Installateur.cs'))
    foreach ($argu in $arguments) { $info.ArgumentList.Add($argu) }
    $proc = [Diagnostics.Process]::Start($info)
    try { $proc.WaitForExit(); if ($proc.ExitCode) { throw "Compilation de l’installateur en échec." } }
    finally { $proc.Dispose() }
    # Le certificat de cet EXE reste extérieur aux magasins de confiance. La clé ne quitte pas la compilation.
    $pfx = Join-Path $temp.FullName 'assemblage.pfx'
    [IO.File]::WriteAllBytes($pfx,$cert.Export([Security.Cryptography.X509Certificates.X509ContentType]::Pfx))
    $sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    $outil = Get-ChildItem $sdk -Directory | Where-Object Name -Match '^10\.' | Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64/signtool.exe' } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (!$outil) { throw 'SignTool du SDK Windows est requis pour assembler la politique.' }
    $sdkSigne = Get-AuthenticodeSignature -LiteralPath $outil
    if ($sdkSigne.Status -ne 'Valid' -or $sdkSigne.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') {
        throw 'Signature de SignTool non reconnue.'
    }
    $signature = [Diagnostics.ProcessStartInfo]::new($outil)
    $signature.UseShellExecute = $false
    $signature.CreateNoWindow = $true
    foreach ($argu in 'sign','/fd','SHA256','/f',$pfx,$exe) { $signature.ArgumentList.Add($argu) }
    $p = [Diagnostics.Process]::Start($signature)
    try { $p.WaitForExit(); if ($p.ExitCode) { throw 'Signature de cet assemblage en échec.' } } finally { $p.Dispose() }
    if ((Get-AuthenticodeSignature -LiteralPath $exe).SignerCertificate.Thumbprint -ne $cert.Thumbprint) { throw 'Signataire de livraison incohérent.' }
    $null = & (Join-Path $PSScriptRoot 'verifier-noms.ps1') -Chemins $fin,$exe
    [IO.File]::Copy($exe, $sortie, $false)
    $empreinte = Get-FileHash -LiteralPath $sortie -Algorithm SHA256
    if ($AvecPage) {
        $nom = [Uri]::EscapeDataString([IO.Path]::GetFileName($sortie))
        $html = $modele.Replace('{{fichier}}', $nom).Replace('{{version}}', $version.ToString(3)).Replace('{{sha256}}', $empreinte.Hash)
        $flux = [IO.File]::Open($page, 'CreateNew', 'Write', 'None')
        try { $flux.Write([Text.Encoding]::UTF8.GetBytes($html)) } finally { $flux.Dispose() }
    }
    $empreinte
} finally {
    if ($cert) { $cert.Dispose() }
    if ($rsa) { $rsa.Dispose() }
    foreach ($fichier in (Get-ChildItem -LiteralPath $temp.FullName -File).FullName) {
        if ([IO.File]::Exists($fichier)) { [IO.File]::Delete($fichier) }
    }
    [IO.Directory]::Delete($temp.FullName, $false)
}
