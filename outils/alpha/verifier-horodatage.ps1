#Requires -Version 7.6
# Contrôle du jeton RFC 3161 incorporé à la signature primaire d’un fichier.
# La vérification Windows du fichier complet et du catalogue reste indépendante.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Fichier,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$Editeur
)
$ErrorActionPreference = 'Stop'
$item = Get-Item -LiteralPath $Fichier
if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Fichier de signature ordinaire requis.'
}
$flux = [IO.File]::OpenRead($item.FullName)
try {
    if ($item.Extension -eq '.cat') {
        if ($flux.Length -gt 16MB) { throw 'Catalogue trop grand.' }
        $donnees = [byte[]]::new($flux.Length)
        $flux.ReadExactly($donnees)
    } else {
        $pe = [Reflection.PortableExecutable.PEReader]::new($flux, [Reflection.PortableExecutable.PEStreamOptions]::LeaveOpen)
        try {
            $table = $pe.PEHeaders.PEHeader.CertificateTableDirectory
            $debut = [long]$table.RelativeVirtualAddress
            if ($debut -le 0 -or $table.Size -le 8 -or $table.Size -gt 16MB -or
                $debut + $table.Size -gt $flux.Length) { throw 'Table de signature PE absente ou invalide.' }
            $flux.Position = $debut
            $entete = [byte[]]::new(8)
            $flux.ReadExactly($entete)
            $longueur = [BitConverter]::ToUInt32($entete, 0)
            if ($longueur -le 8 -or $longueur -gt $table.Size -or
                ($longueur + 7 -band -8) -ne $table.Size -or
                [BitConverter]::ToUInt16($entete, 4) -ne 0x200 -or
                [BitConverter]::ToUInt16($entete, 6) -ne 2) { throw 'Signature PE ambiguë ou invalide.' }
            $donnees = [byte[]]::new($longueur - 8)
            $flux.ReadExactly($donnees)
        } finally { $pe.Dispose() }
    }
} finally { $flux.Dispose() }

$cms = [Security.Cryptography.Pkcs.SignedCms]::new()
$cms.Decode($donnees)
if ($cms.SignerInfos.Count -ne 1) { throw 'Une signature primaire unique est requise.' }
$signature = $cms.SignerInfos[0]
if (!$signature.Certificate -or $signature.Certificate.GetCertHashString('SHA256') -ne $Editeur) {
    throw 'Éditeur inattendu.'
}
# Contrôle cryptographique CMS. La confiance Windows de l’éditeur alpha est
# contrôlée après l’accord explicite de l’utilisateur, jamais ajoutée par cet outil.
$signature.CheckSignature($true)
$jetons = @($signature.UnsignedAttributes | Where-Object { $_.Oid.Value -eq '1.3.6.1.4.1.311.3.3.1' })
if ($jetons.Count -ne 1 -or $jetons[0].Values.Count -ne 1) {
    throw "Horodatage RFC 3161 absent ou ambigu pour $($item.Name)."
}
$der = [ReadOnlyMemory[byte]]::new($jetons[0].Values[0].RawData)
$jeton = $null
$lu = 0
$autorite = $null
if (![Security.Cryptography.Pkcs.Rfc3161TimestampToken]::TryDecode($der, [ref]$jeton, [ref]$lu) -or
    $lu -ne $der.Length -or $jeton.TokenInfo.HashAlgorithmId.Value -ne '2.16.840.1.101.3.4.2.1' -or
    !$jeton.VerifySignatureForSignerInfo($signature, [ref]$autorite, $null)) {
    throw 'Le jeton RFC 3161 SHA-256 ne valide pas cette signature.'
}
$date = $jeton.TokenInfo.Timestamp.UtcDateTime
$debutValidite = $signature.Certificate.NotBefore.ToUniversalTime()
$finValidite = $signature.Certificate.NotAfter.ToUniversalTime()
$instant = [datetime]::UtcNow
if ($date -lt $debutValidite -or $date -gt $finValidite) {
    throw ("Jeton du {0:o} hors validité du certificat du {1:o} au {2:o}." -f $date,$debutValidite,$finValidite)
}
# Les jetons observés dans la VM ont entre 575 et 1 059 ms d’avance.
# Attendre la date signée dans la limite de temps de l’opération. Un retour
# prématuré du minuteur ne vaut jamais acceptation d’un jeton futur.
$limite = [timespan]::FromSeconds(90)
$chrono = [Diagnostics.Stopwatch]::StartNew()
while ($date -gt $instant) {
    $attente = $date - $instant
    if ($attente -gt ($limite - $chrono.Elapsed)) { break }
    Start-Sleep -Milliseconds ([int][Math]::Ceiling($attente.TotalMilliseconds))
    $instant = [datetime]::UtcNow
}
if ($date -gt $instant) {
    throw ("Jeton du {0:o} postérieur à l’horloge locale du {1:o}." -f $date,$instant)
}
$chaine = [Security.Cryptography.X509Certificates.X509Chain]::new()
try {
    $chaine.ChainPolicy.ExtraStore.AddRange($jeton.AsSignedCms().Certificates)
    [void]$chaine.ChainPolicy.ApplicationPolicy.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.8'))
    $chaine.ChainPolicy.VerificationTime = $date
    $chaine.ChainPolicy.RevocationMode = 'Online'
    $chaine.ChainPolicy.RevocationFlag = 'ExcludeRoot'
    if (!$chaine.Build($autorite)) {
        throw ("Autorité d’horodatage non vérifiée. " + ($chaine.ChainStatus.Status -join ', '))
    }
    [pscustomobject]@{
        Fichier = $item.Name
        EmpreinteEditeur = $Editeur
        HorodatageUTC = $date.ToString('o')
        Autorite = $autorite.Subject
        EmpreinteAutorite = $autorite.GetCertHashString('SHA256')
    }
} finally { $chaine.Dispose() }
