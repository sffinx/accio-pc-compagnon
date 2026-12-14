#Requires -Version 7.6
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Compagnon,
    [string]$Interface,
    [Parameter(Mandatory)][string]$Pont,
    [Parameter(Mandatory)][string]$Moteur,
    [string]$InventaireMoteur = (Join-Path $Moteur 'fichiers-moteur.json'),
    [string]$ConfigurationMoteur = (Join-Path $Moteur 'installation-moteur.json'),
    [Parameter(Mandatory)][string]$LicencesMoteur,
    [Parameter(Mandatory)][string]$Pilote,
    [string]$CertificatAlpha,
    [Parameter(Mandatory)][string]$Manette,
    [string]$SourceMiseAJour,
    [ValidatePattern('^\d+\.\d+\.\d+$')][string]$VersionMinimale,
    [string[]]$EditeursEcran,
    [string[]]$EditeursManette,
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][ValidateRange(1, [long]::MaxValue)][long]$Sequence
)
$ErrorActionPreference = 'Stop'
$versionPaquet = [uint32[]]($Version.Split('.'))
$avecEditeurs = $PSBoundParameters.ContainsKey('EditeursEcran') -or $PSBoundParameters.ContainsKey('EditeursManette')
if ($avecEditeurs) {
    foreach ($nom in 'EditeursEcran', 'EditeursManette') {
        $listeEditeurs = $PSBoundParameters[$nom]
        if (!$listeEditeurs -or $listeEditeurs.Count -gt 16) { throw "Liste de certificats invalide pour $nom." }
        foreach ($empreinte in $listeEditeurs) {
            if ($empreinte -cnotmatch '\A[0-9a-fA-F]{64}\z') { throw "Empreinte de certificat invalide pour $nom." }
        }
    }
}
$profilNvidia = $false
$coordinationDiffusion = $false
$moteurNatif = $false
if ($PSBoundParameters.ContainsKey('ConfigurationMoteur') -or (Test-Path -LiteralPath $ConfigurationMoteur)) {
    $configuration = Get-Item -LiteralPath $ConfigurationMoteur
    if ($configuration.Length -gt 4096) { throw 'Configuration du moteur trop grande.' }
    $options = Get-Content -LiteralPath $configuration.FullName -Raw | ConvertFrom-Json -AsHashtable
    if ($options -isnot [System.Collections.IDictionary] -or
        @($options.Keys | Where-Object { $_ -cnotin 'profil_nvidia', 'coordination_diffusion', 'moteur_natif' }).Count -or
        $options.profil_nvidia -isnot [bool] -or
        ($options.ContainsKey('coordination_diffusion') -and $options.coordination_diffusion -isnot [bool]) -or
        ($options.ContainsKey('moteur_natif') -and $options.moteur_natif -isnot [bool])) {
        throw 'Configuration du profil graphique du moteur invalide.'
    }
    $profilNvidia = $options.profil_nvidia
    $coordinationDiffusion = $options.coordination_diffusion -eq $true
    $moteurNatif = $options.moteur_natif -eq $true
} elseif ($avecEditeurs) {
    throw 'La configuration du moteur est nécessaire pour préparer une distribution.'
}
if (!$moteurNatif) {
    throw 'Seul le moteur natif est admis dans un nouveau paquet Accio PC.'
}
if ($profilNvidia -or $coordinationDiffusion) {
    throw 'Options historiques incompatibles avec le moteur natif.'
}
$fichiers = [ordered]@{
    'accio-pc.exe' = $Compagnon
    'accio-pc-reseau.exe' = $Pont
    'pilotes/manette/ViGEmBus.exe' = $Manette
    'pilotes/ecran/AccioVDD.inf' = Join-Path $Pilote 'AccioVDD.inf'
    'pilotes/ecran/AccioVDD.cat' = Join-Path $Pilote 'AccioVDD.cat'
    'pilotes/ecran/AccioVDD.dll' = Join-Path $Pilote 'AccioVDD.dll'
    'licences/ecran/LICENSE-amont' = Join-Path $PSScriptRoot '../pilote/ecran-virtuel/LICENSE-amont'
}
if ($Interface) {
    $fichiers.Add('accio-pc-bureau.exe', (Get-Item -LiteralPath $Interface).FullName)
}
$liste = Get-Item -LiteralPath $InventaireMoteur
if ($PSBoundParameters.ContainsKey('CertificatAlpha')) {
    $public = Get-Item -LiteralPath $CertificatAlpha
    if ($public.Length -gt 16384 -or $public.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Fichier du certificat alpha invalide.'
    }
    $cert = [Security.Cryptography.X509Certificates.X509CertificateLoader]::LoadCertificateFromFile($public.FullName)
    try {
        $empreinte = (Get-FileHash -LiteralPath $public.FullName).Hash
        $usage = $cert.Extensions['2.5.29.15']
        $usages = @($cert.Extensions['2.5.29.37'].EnhancedKeyUsages | ForEach-Object Value)
        if ($cert.HasPrivateKey -or $cert.GetCertHashString('SHA256') -ne $empreinte -or
            $EditeursEcran -notcontains $empreinte -or $cert.Subject -ne $cert.Issuer -or
            $cert.Extensions['2.5.29.19'].CertificateAuthority -or $usage.KeyUsages -ne 'DigitalSignature' -or
            $usages.Count -ne 1 -or $usages[0] -ne '1.3.6.1.5.5.7.3.3' -or
            $cert.NotBefore -gt (Get-Date) -or $cert.NotAfter -le (Get-Date)) {
            throw 'Certificat public alpha de signature de code dédié au pilote requis.'
        }
        foreach ($nom in 'AccioVDD.dll', 'AccioVDD.cat') {
            $signataire = (Get-AuthenticodeSignature -LiteralPath (Join-Path $Pilote $nom)).SignerCertificate
            if (!$signataire -or $signataire.GetCertHashString('SHA256') -ne $empreinte) {
                throw "Le signataire de $nom diffère du certificat alpha."
            }
        }
        $fichiers.Add('pilotes/ecran/AccioVDD.cer', $public.FullName)
    } finally { $cert.Dispose() }
}
if ($liste.Length -gt 1MB) { throw 'Inventaire du moteur trop grand.' }
$relatifs = Get-Content -LiteralPath $liste.FullName -Raw | ConvertFrom-Json -NoEnumerate
$executableMoteur = 'punktfunk-host.exe'
if ($relatifs -isnot [array] -or $relatifs.Count -gt 1024 -or $relatifs -notcontains $executableMoteur) {
    throw 'Inventaire du moteur incomplet ou invalide.'
}
if ($relatifs -notcontains 'punktfunk-capture-worker.exe' -or $relatifs -contains 'accio-pc-moteur.exe') {
    throw 'Inventaire du moteur natif incohérent.'
}
foreach ($relatif in $relatifs) {
    if ($relatif -isnot [string] -or $relatif.Length -gt 230) { throw 'Chemin de moteur invalide.' }
    $source = (Get-Item -LiteralPath $Moteur).FullName
    foreach ($segment in $relatif.Split('/')) {
        if ($segment -cnotmatch '^[A-Za-z0-9_.-]{1,100}$' -or $segment.EndsWith('.') -or
            $segment -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(\.|$)') { throw 'Chemin de moteur invalide.' }
        $source = Join-Path $source $segment
        if ((Get-Item -LiteralPath $source).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Lien refusé dans le contenu du moteur.'
        }
    }
    $fichiers.Add("engine/$relatif", $source)
}
$mentions = @(Get-ChildItem -LiteralPath $LicencesMoteur -File -Recurse)
if (!$mentions.Count) { throw 'Dossier des licences du moteur vide.' }
$racineLicences = (Get-Item -LiteralPath $LicencesMoteur).FullName
foreach ($mention in $mentions) {
    $relatif = [IO.Path]::GetRelativePath($racineLicences, $mention.FullName).Replace('\', '/')
    $fichiers.Add("licences/moteur/$relatif", $mention.FullName)
}
$destinationFinale = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $destinationFinale) { throw 'Le dossier de destination existe déjà.' }
$parent = (Get-Item -LiteralPath ([IO.Path]::GetDirectoryName($destinationFinale))).FullName
$temporaire = Join-Path $parent ('.accio-paquet-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temporaire | Out-Null
try {
    $inventaire = foreach ($nom in ($fichiers.Keys | Sort-Object -CaseSensitive -Culture en-US)) {
        $source = Get-Item -LiteralPath $fichiers[$nom]
        if ($source.PSIsContainer -or ($source.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Fichier ordinaire attendu pour $nom."
        }
        $cible = Join-Path $temporaire $nom
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($cible)) | Out-Null
        [IO.File]::Copy($source.FullName, $cible, $false)
        [ordered]@{
            chemin = $nom
            taille = (Get-Item -LiteralPath $cible).Length
            sha256 = (Get-FileHash -LiteralPath $cible -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    $manifeste = [ordered]@{
        schema = 1
        sequence = $Sequence
        version = $versionPaquet
        plateforme = 'x86_64-pc-windows-msvc'
        windows_minimum = 22000
        profil_nvidia = $profilNvidia
        coordination_diffusion = $coordinationDiffusion
        fichiers = @($inventaire)
    }
    if ($PSBoundParameters.ContainsKey('SourceMiseAJour')) {
        $uri = [Uri]::new($SourceMiseAJour, [UriKind]::Absolute)
        if ($uri.Scheme -ne 'https' -or $uri.UserInfo -or $uri.Query -or $uri.Fragment) { throw 'Adresse HTTPS de publication invalide.' }
        $manifeste.source_mise_a_jour = $SourceMiseAJour
    }
    if ($VersionMinimale) {
        $minimum = [uint32[]]($VersionMinimale.Split('.'))
        for ($i = 0; $i -lt 3; $i++) {
            if ($minimum[$i] -gt $versionPaquet[$i]) { throw 'Version minimale supérieure à la version proposée.' }
            if ($minimum[$i] -lt $versionPaquet[$i]) { break }
        }
        $manifeste.version_minimale = $minimum
    }
    $manifeste.moteur_natif = $true
    if ($avecEditeurs) {
        $manifeste.editeurs = [ordered]@{ ecran = $EditeursEcran; manette = $EditeursManette }
    }
    $json = ConvertTo-Json $manifeste -Depth 5 -Compress
    [IO.File]::WriteAllText((Join-Path $temporaire 'manifeste.json'), $json, [Text.UTF8Encoding]::new($false))
    [IO.Directory]::Move($temporaire, $destinationFinale)
    Write-Output "Paquet préparé : $($inventaire.Count) fichiers. Manifeste en attente de signature."
} finally {
    if (Test-Path -LiteralPath $temporaire) {
        $reste = Get-Item -LiteralPath $temporaire
        if ($reste.Parent.FullName -ne $parent -or $reste.Name -notmatch '^\.accio-paquet-[a-f0-9]{32}$' -or
            ($reste.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Dossier temporaire inattendu.' }
        Remove-Item -LiteralPath $reste.FullName -Recurse -Force
    }
}
