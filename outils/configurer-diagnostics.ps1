#Requires -Version 7.6
[CmdletBinding(DefaultParameterSetName='Serveur')]
param(
    [Parameter(Mandatory, ParameterSetName='Sonde')]
    [Parameter(Mandatory, ParameterSetName='Serveur')][string]$Serveur,
    [Parameter(Mandatory, ParameterSetName='Sonde')][switch]$Tester,
    [Parameter(Mandatory, ParameterSetName='Pause')][switch]$Suspendre,
    [Parameter(Mandatory, ParameterSetName='Lecture')][switch]$Etat,
    [string]$Sortie = (Join-Path $env:LOCALAPPDATA ("AccioPC-dev\destinations\" + [Guid]::NewGuid().ToString('N'))),
    [string]$Outil = (Join-Path $env:LOCALAPPDATA 'AccioPC-dev\publication-diagnostics\release\accio-publication.exe'),
    [Parameter(ParameterSetName='Serveur')]
    [Parameter(ParameterSetName='Pause')]
    [switch]$Publier
)
$ErrorActionPreference = 'Stop'
$depot = 'sffinx/accio-pc-compagnon'
$chemin = 'windows/alpha/diagnostics/destination.bin'
$annuaire = "https://sffinx.github.io/accio-pc-compagnon/$chemin"
if (!$Tester -and !(Test-Path -LiteralPath $Outil -PathType Leaf)) { throw "Outil de signature introuvable. Consulte docs/diagnostics.md ou indique -Outil." }
$url = $null
if ($PSCmdlet.ParameterSetName -in 'Serveur','Sonde') {
    if ($Serveur -cnotmatch '\Ahttps://[a-zA-Z0-9.-]+(:[0-9]{1,5})?\z' -or
        ([Uri]$Serveur).HostNameType -ne 'Dns' -or ([Uri]$Serveur).Port -le 0 -or
        ([Uri]$Serveur).IsLoopback -or ([Uri]$Serveur).Host -notmatch '\.' -or ([Uri]$Serveur).Host.EndsWith('.')) {
        throw 'Indique une origine HTTPS sans chemin, identifiant ni paramètre.'
    }
    $url = ([Uri]$Serveur).GetLeftPart([UriPartial]::Authority) + '/accio/v1/rapports'
    if ($Publier -or $Tester) {
        # La sonde ne contient aucune donnée du poste et ne crée aucun rapport.
        $defi = [Guid]::NewGuid().ToString('N')
        $sonde = @{usage='accio-diagnostics-sonde-v1'; defi=$defi} | ConvertTo-Json -Compress
        $reponse = Invoke-WebRequest -Method Post -Uri $url -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($sonde)) -MaximumRedirection 0 -ConnectionTimeoutSeconds 10 -OperationTimeoutSeconds 15
        if ($reponse.StatusCode -ne 200 -or $reponse.Content -cne "accio-diagnostics-v1/$defi") {
            throw 'Le serveur ne reconnaît pas le protocole de dépôt. La destination reste inchangée.'
        }
        if ($Tester) {return "Le serveur répond au protocole de dépôt. Aucun rapport envoyé. Aucun changement publié."}
    }
} elseif (!$Suspendre -and !$Etat) { throw 'Confirme la suspension de la collecte.' }
$sortieComplete = [IO.Path]::GetFullPath($Sortie)
if (Test-Path -LiteralPath $sortieComplete) { throw 'Choisis un nouveau dossier pour cette publication.' }
[IO.Directory]::CreateDirectory($sortieComplete) | Out-Null
if ($Etat) {
    $lu = Join-Path $sortieComplete 'destination.bin'
    $r = Invoke-WebRequest -Uri $annuaire -MaximumRedirection 0 -ConnectionTimeoutSeconds 10 -OperationTimeoutSeconds 15 -SkipHttpErrorCheck -OutFile $lu -PassThru
    if ($r.StatusCode -eq 404) {return 'Aucune destination publiée. Envoi au collecteur indisponible.'}
    $taille = (Get-Item -LiteralPath $lu).Length
    if ($r.StatusCode -ne 200 -or $taille -lt 4692 -or $taille -gt 7763) {throw 'Configuration distante absente ou invalide.'}
    $octets = [IO.File]::ReadAllBytes($lu)
    [IO.File]::WriteAllBytes((Join-Path $sortieComplete 'manifeste.sig'), $octets[0..4690])
    [IO.File]::WriteAllBytes((Join-Path $sortieComplete 'manifeste.json'), $octets[4691..($octets.Length-1)])
    & $Outil verifier $sortieComplete
    if ($LASTEXITCODE -ne 0) {throw 'Les signatures de la destination ne sont pas valides.'}
    $configuration = Get-Content -LiteralPath (Join-Path $sortieComplete 'manifeste.json') -Raw | ConvertFrom-Json
    if ($configuration.usage -cne 'accio-diagnostics-v1') {throw 'Ce fichier ne concerne pas les diagnostics.'}
    $instant = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    if ($configuration.expiration -le $instant -or $configuration.emission -gt $instant) {return 'Configuration hors de sa période de validité. Envoi suspendu.'}
    if (!$configuration.url) {return 'Collecte suspendue. Export local disponible.'}
    return [PSCustomObject]@{Destination=$configuration.url;Expiration=[DateTimeOffset]::FromUnixTimeSeconds($configuration.expiration).LocalDateTime;Sequence=$configuration.sequence}
}
$instant = [DateTimeOffset]::UtcNow
$annonce = [ordered]@{
    usage='accio-diagnostics-v1'
    sequence=$instant.ToUnixTimeMilliseconds()
    emission=$instant.AddMinutes(-5).ToUnixTimeSeconds()
    expiration=$instant.AddDays(30).ToUnixTimeSeconds()
    url=$url
}
$fichier = Join-Path $sortieComplete 'manifeste.json'
$annonce | ConvertTo-Json -Compress | Set-Content -LiteralPath $fichier -Encoding utf8 -NoNewline
& (Join-Path $PSScriptRoot 'signer-manifeste.ps1') -Paquet $sortieComplete -Outil $Outil
[byte[]]$signature = [IO.File]::ReadAllBytes((Join-Path $sortieComplete 'manifeste.sig'))
if ($signature.Length -ne 4691) {throw 'Signature de destination incomplète.'}
[byte[]]$contenu = $signature + [IO.File]::ReadAllBytes($fichier)
$cible = Join-Path $sortieComplete 'destination.bin'
[IO.File]::WriteAllBytes($cible,$contenu)
if (!$Publier) {return $cible}
$api = "repos/$depot/contents/$chemin"
$corps = @{
    message='Actualiser la destination signée des diagnostics pour les versions alpha'
    branch='gh-pages'
    content=[Convert]::ToBase64String($contenu)
}
$arbre = gh api "repos/$depot/git/trees/gh-pages?recursive=1" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $arbre.truncated -or !$arbre.sha) { throw 'Lecture du canal de distribution impossible.' }
$avant = $arbre.tree | Where-Object path -CEQ $chemin
if ($avant) { $corps.sha = $avant.sha }
$corps | ConvertTo-Json -Compress | gh api -X PUT $api --input - --silent
if ($LASTEXITCODE -ne 0) { throw "La configuration signée n’a pas été publiée." }
$attendu = (Get-FileHash -LiteralPath $cible -Algorithm SHA256).Hash
foreach ($essai in 1..30) {
    $relecture = Join-Path $sortieComplete 'relecture.bin'
    try {
        Invoke-WebRequest $annuaire -OutFile $relecture -MaximumRedirection 0 -ConnectionTimeoutSeconds 10 -OperationTimeoutSeconds 15
        if ((Get-FileHash -LiteralPath $relecture -Algorithm SHA256).Hash -ceq $attendu) {return "Configuration publiée et vérifiée. SHA-256 $attendu"}
    } catch { if ($essai -eq 30) {throw} }
    Start-Sleep -Seconds 5
}
throw 'Le canal public ne confirme pas encore cette configuration.'
